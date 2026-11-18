//! `wright image` — package a launched root into a system image.
//!
//! This operation is deliberately downstream of `wright launch`. Launch owns
//! the root filesystem and the boot contract; image packaging owns the
//! artifact format, the exclusions, and the output manifest. Keeping them
//! separate means a root can be inspected, repaired, or re-imaged without
//! rebuilding it, and image packaging can require host tools without turning
//! every launch into an ISO build.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::error::{Result, WrightError};
use wright_part::folio::BootManifest;
use wright_part::system::SystemManifest;

/// Output format requested by the operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    /// A squashfs of the root filesystem. Not bootable by itself.
    Squashfs,
    /// A hybrid BIOS/UEFI ISO containing the squashfs, kernel, initramfs, and
    /// a GRUB menu.
    Iso,
}

impl ImageFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Squashfs => "squashfs",
            Self::Iso => "iso",
        }
    }
}

/// Host tools used for the parts of image assembly that are not reasonable to
/// reimplement. Paths are explicit so tests and non-standard hosts can
/// override them without mutating process-global environment state.
#[derive(Debug, Clone)]
pub struct ImageTools {
    pub mksquashfs: PathBuf,
    pub grub_mkrescue: PathBuf,
}

impl Default for ImageTools {
    fn default() -> Self {
        Self {
            mksquashfs: PathBuf::from("mksquashfs"),
            grub_mkrescue: PathBuf::from("grub-mkrescue"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ImageRequest {
    pub root: PathBuf,
    pub output: PathBuf,
    pub format: ImageFormat,
    pub label: String,
    /// Keep parts/store/source/ledger/workshop directories in the image.
    pub keep_build_state: bool,
    /// Where to write the image manifest. Defaults to `<output>.wright-image.toml`.
    pub manifest: Option<PathBuf>,
    pub dry_run: bool,
    /// Replace an existing output file.
    pub force: bool,
    pub tools: ImageTools,
}

#[derive(Debug)]
pub struct ImageOutcome {
    pub output: PathBuf,
    pub manifest: PathBuf,
    pub sha256: String,
    pub bytes: u64,
}

const IMAGE_MANIFEST_FORMAT: u32 = 1;

#[derive(Debug, Serialize)]
struct ImageManifest {
    format: u32,
    image_format: String,
    label: String,
    built_at: String,
    output: String,
    output_sha256: String,
    output_size: u64,
    system: SystemManifest,
}

const BUILD_STATE_DIRS: &[&str] = &[
    "var/lib/wright/parts",
    "var/lib/wright/store",
    "var/lib/wright/sources",
    "var/lib/wright/ledger",
    "var/lib/wright/hooks",
    "var/lib/wright/staging",
    "var/lib/wright/locks",
    "var/log/wright",
    "var/tmp/wright/workshop",
];

pub async fn execute_image(request: ImageRequest) -> Result<ImageOutcome> {
    if request.root == Path::new("/") {
        return Err(WrightError::ValidationError(
            "wright image refuses to read `/`; point --root at a launched staging root".into(),
        ));
    }
    if request.label.is_empty() || request.label.len() > 32 {
        return Err(WrightError::ValidationError(
            "image label must be between 1 and 32 characters".into(),
        ));
    }
    let root = absolute(&request.root);
    if root == Path::new("/") {
        return Err(WrightError::ValidationError(
            "wright image refuses to read `/`; point --root at a launched staging root".into(),
        ));
    }
    if !root.is_dir() {
        return Err(WrightError::ValidationError(format!(
            "image root {} is not a directory",
            root.display()
        )));
    }
    let root = root
        .canonicalize()
        .map_err(|e| WrightError::context(format!("resolve image root {}", root.display()), e))?;
    if root == Path::new("/") {
        return Err(WrightError::ValidationError(
            "image root resolves to `/`; refusing to read the live system".into(),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let target = fs::metadata(&root)
            .map_err(|e| WrightError::context(format!("stat image root {}", root.display()), e))?;
        let live = fs::metadata("/").map_err(|e| WrightError::context("stat live root", e))?;
        if target.dev() == live.dev() && target.ino() == live.ino() {
            return Err(WrightError::ValidationError(
                "image root is a bind mount of `/`; refusing to read the live system".into(),
            ));
        }
    }

    let mut system = SystemManifest::load(&root)?.ok_or_else(|| {
        WrightError::ValidationError(format!(
            "{} has no {} — run `wright launch` first",
            root.display(),
            wright_part::system::SYSTEM_MANIFEST_PATH
        ))
    })?;
    let boot = SystemManifest::boot_contract(&root)?;
    system.boot = boot.clone();

    if let Some(boot) = &boot {
        let issues = boot.verify(&root);
        if !issues.is_empty() {
            return Err(WrightError::ValidationError(format!(
                "boot contract is not satisfied:\n  {}",
                issues.join("\n  ")
            )));
        }
    }
    if request.format == ImageFormat::Iso {
        validate_iso_boot(&boot)?;
    }

    let output = absolute(&request.output);
    if output == Path::new("/") || output == root {
        return Err(WrightError::ValidationError(
            "image output must be a file outside the source root".into(),
        ));
    }
    if output.starts_with(&root) {
        return Err(WrightError::ValidationError(format!(
            "image output {} must be outside the source root {}",
            output.display(),
            root.display()
        )));
    }
    if output.is_dir() {
        return Err(WrightError::ValidationError(format!(
            "image output {} is a directory",
            output.display()
        )));
    }
    if !request.dry_run && output.exists() && !request.force {
        return Err(WrightError::ValidationError(format!(
            "image output {} already exists; pass --force to replace it",
            output.display()
        )));
    }
    let manifest = manifest_path(&request, &output);
    if manifest == output || manifest.is_dir() {
        return Err(WrightError::ValidationError(format!(
            "image manifest {} must be a separate file from the output",
            manifest.display()
        )));
    }
    if manifest.starts_with(&root) {
        return Err(WrightError::ValidationError(format!(
            "image manifest {} must be outside the source root {}",
            manifest.display(),
            root.display()
        )));
    }
    if !request.dry_run && manifest.exists() && !request.force {
        return Err(WrightError::ValidationError(format!(
            "image manifest {} already exists; pass --force to replace it",
            manifest.display()
        )));
    }
    if request.dry_run {
        let work =
            tempfile::tempdir().map_err(|e| WrightError::context("create preview workspace", e))?;
        let rootfs = work.path().join("rootfs.squashfs");
        let squash_args = squashfs_args(&root, &rootfs, request.keep_build_state);
        print_command(&request.tools.mksquashfs, &squash_args);
        if request.format == ImageFormat::Squashfs {
            crate::cli_output!(
                "[dry-run] would move {} to {}",
                rootfs.display(),
                output.display()
            );
        } else {
            let iso_dir = work.path().join("iso");
            let iso_output = work.path().join("image.iso");
            print_iso_plan(
                &request.tools.grub_mkrescue,
                &root,
                &iso_dir,
                &iso_output,
                &request.label,
                boot.as_ref().expect("validated above"),
            )?;
            crate::cli_output!(
                "[dry-run] would move {} to {}",
                iso_output.display(),
                output.display()
            );
        }
        crate::cli_output!(
            "[dry-run] would write image manifest {}",
            manifest.display()
        );
        return Ok(ImageOutcome {
            output,
            manifest,
            sha256: String::new(),
            bytes: 0,
        });
    }

    if let Some(parent) = output.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| {
            WrightError::context(
                format!("failed to create output directory {}", parent.display()),
                e,
            )
        })?;
    }

    let work = tempfile::Builder::new()
        .prefix("wright-image-")
        .tempdir_in(output.parent().unwrap_or_else(|| Path::new(".")))
        .map_err(|e| WrightError::context("create image workspace", e))?;

    let rootfs = work.path().join("rootfs.squashfs");

    let squash_args = squashfs_args(&root, &rootfs, request.keep_build_state);
    if let Err(error) = run_tool(&request.tools.mksquashfs, &squash_args, "mksquashfs").await {
        let _ = fs::remove_file(&rootfs);
        return Err(error);
    }
    require_nonempty_file(&rootfs, "rootfs squashfs")?;

    if request.format == ImageFormat::Squashfs {
        fs::rename(&rootfs, &output).map_err(|e| {
            WrightError::context(
                format!("move {} to {}", rootfs.display(), output.display()),
                e,
            )
        })?;
    } else {
        let iso_dir = work.path().join("iso");
        build_iso_dir(
            &root,
            &iso_dir,
            &rootfs,
            &request.label,
            boot.as_ref().expect("validated above"),
        )?;
        let iso_output = work.path().join("image.iso");
        let args = vec![
            OsString::from("-o"),
            iso_output.as_os_str().to_os_string(),
            OsString::from("--volid"),
            OsString::from(&request.label),
            iso_dir.as_os_str().to_os_string(),
        ];
        if let Err(error) = run_tool(&request.tools.grub_mkrescue, &args, "grub-mkrescue").await {
            let _ = fs::remove_file(&iso_output);
            return Err(error);
        }
        require_nonempty_file(&iso_output, "ISO")?;
        fs::rename(&iso_output, &output).map_err(|e| {
            WrightError::context(
                format!("move {} to {}", iso_output.display(), output.display()),
                e,
            )
        })?;
    }

    let bytes = fs::metadata(&output)
        .map_err(|e| WrightError::context(format!("stat {}", output.display()), e))?
        .len();
    let sha256 = sha256_file(&output)?;
    let image_manifest = ImageManifest {
        format: IMAGE_MANIFEST_FORMAT,
        image_format: request.format.as_str().to_string(),
        label: request.label.clone(),
        built_at: chrono::Utc::now().to_rfc3339(),
        output: output.display().to_string(),
        output_sha256: sha256.clone(),
        output_size: bytes,
        system,
    };
    let manifest_body = toml::to_string_pretty(&image_manifest)
        .map_err(|e| WrightError::context("serialize image manifest", e))?;
    if let Some(parent) = manifest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| {
            WrightError::context(
                format!("failed to create manifest directory {}", parent.display()),
                e,
            )
        })?;
    }
    fs::write(&manifest, manifest_body).map_err(|e| {
        WrightError::context(
            format!("failed to write image manifest {}", manifest.display()),
            e,
        )
    })?;

    Ok(ImageOutcome {
        output,
        manifest,
        sha256,
        bytes,
    })
}

fn validate_iso_boot(boot: &Option<BootManifest>) -> Result<()> {
    let Some(boot) = boot else {
        return Err(WrightError::ValidationError(
            "ISO output requires a [boot] contract with a kernel and initramfs".into(),
        ));
    };
    if boot.kernel.is_none() {
        return Err(WrightError::ValidationError(
            "ISO output requires [boot].kernel".into(),
        ));
    }
    if boot.initramfs.is_empty() {
        return Err(WrightError::ValidationError(
            "ISO output requires at least one [boot].initramfs entry".into(),
        ));
    }
    Ok(())
}

fn squashfs_args(root: &Path, dest: &Path, keep_build_state: bool) -> Vec<OsString> {
    let mut args = vec![
        root.as_os_str().to_os_string(),
        dest.as_os_str().to_os_string(),
        OsString::from("-noappend"),
        OsString::from("-comp"),
        OsString::from("zstd"),
    ];
    if !keep_build_state {
        args.push(OsString::from("-e"));
        args.extend(BUILD_STATE_DIRS.iter().map(OsString::from));
    }
    args
}

fn build_iso_dir(
    root: &Path,
    iso_dir: &Path,
    rootfs: &Path,
    label: &str,
    boot: &BootManifest,
) -> Result<()> {
    fs::create_dir_all(iso_dir.join("boot/grub"))
        .map_err(|e| WrightError::context(format!("create ISO tree {}", iso_dir.display()), e))?;
    fs::create_dir_all(iso_dir.join("LiveOS"))
        .map_err(|e| WrightError::context("create LiveOS directory", e))?;
    fs::copy(rootfs, iso_dir.join("LiveOS/rootfs.squashfs"))
        .map_err(|e| WrightError::context("copy rootfs squashfs into ISO tree", e))?;

    let kernel = boot.kernel.as_deref().expect("validated");
    let kernel_name = copy_boot_file(root, iso_dir, kernel)?;
    let mut initrd_names = Vec::new();
    for initramfs in &boot.initramfs {
        initrd_names.push(copy_boot_file(root, iso_dir, initramfs)?);
    }

    let cmdline = boot
        .cmdline
        .as_deref()
        .filter(|line| !line.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("root=live:CDLABEL={label}"));
    let initrd = initrd_names
        .iter()
        .map(|name| format!("/boot/{name}"))
        .collect::<Vec<_>>()
        .join(" ");
    let grub = format!(
        "set default=0\nset timeout=5\n\nmenuentry \"Wright Live\" {{\n    linux /boot/{kernel_name} {cmdline}\n    initrd {initrd}\n}}\n"
    );
    fs::write(iso_dir.join("boot/grub/grub.cfg"), grub)
        .map_err(|e| WrightError::context("write GRUB menu", e))?;
    Ok(())
}

fn print_iso_plan(
    grub: &Path,
    root: &Path,
    iso_dir: &Path,
    iso_output: &Path,
    label: &str,
    boot: &BootManifest,
) -> Result<()> {
    // Build the plan in a throwaway directory so the printed file list is the
    // same one the real path would produce.
    let tmp = tempfile::tempdir().map_err(|e| WrightError::context("preview ISO tree", e))?;
    let preview_root = tmp.path().join("rootfs.squashfs");
    fs::write(&preview_root, b"x").map_err(|e| WrightError::context("preview rootfs", e))?;
    build_iso_dir(root, iso_dir, &preview_root, label, boot)?;
    let args = vec![
        OsString::from("-o"),
        iso_output.as_os_str().to_os_string(),
        OsString::from("--volid"),
        OsString::from(label),
        iso_dir.as_os_str().to_os_string(),
    ];
    print_command(grub, &args);
    Ok(())
}

fn copy_boot_file(root: &Path, iso_dir: &Path, contract_path: &str) -> Result<String> {
    let relative = contract_path.trim_start_matches('/');
    let source = root.join(relative);
    let name = source
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            WrightError::ValidationError(format!(
                "boot contract path has no file name: {contract_path}"
            ))
        })?
        .to_string();
    let target = iso_dir.join("boot").join(&name);
    fs::copy(&source, &target).map_err(|e| {
        WrightError::context(
            format!(
                "copy boot artifact {} to {}",
                source.display(),
                target.display()
            ),
            e,
        )
    })?;
    Ok(name)
}

fn manifest_path(request: &ImageRequest, output: &Path) -> PathBuf {
    request
        .manifest
        .clone()
        .unwrap_or_else(|| PathBuf::from(format!("{}.wright-image.toml", output.display())))
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

fn print_command(tool: &Path, args: &[OsString]) {
    let rendered = args
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ");
    crate::cli_output!("[dry-run] {} {}", tool.display(), rendered);
}

async fn run_tool(tool: &Path, args: &[OsString], label: &str) -> Result<()> {
    let output = tokio::process::Command::new(tool)
        .args(args)
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| WrightError::context(format!("spawn {label} ({})", tool.display()), e))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };
        return Err(WrightError::ForgeError(format!(
            "{label} failed (exit {}): {detail}",
            output.status.code().unwrap_or(-1)
        )));
    }
    Ok(())
}

fn require_nonempty_file(path: &Path, label: &str) -> Result<()> {
    let meta = fs::metadata(path)
        .map_err(|e| WrightError::context(format!("stat {label} {}", path.display()), e))?;
    if !meta.is_file() || meta.len() == 0 {
        return Err(WrightError::ForgeError(format!(
            "{label} {} is missing or empty",
            path.display()
        )));
    }
    Ok(())
}

fn sha256_file(path: &Path) -> Result<String> {
    use std::io::Read;
    let mut file = fs::File::open(path)
        .map_err(|e| WrightError::context(format!("open {} for hashing", path.display()), e))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|e| WrightError::context(format!("read {} for hashing", path.display()), e))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use wright_part::folio::BootManifest;
    use wright_part::system::{SYSTEM_MANIFEST_FORMAT, SystemManifest};

    fn fake_tool(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\nset -eu\n{body}\n")).unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).unwrap();
        path
    }

    fn staged_root(temp: &Path) -> PathBuf {
        let root = temp.join("root");
        std::fs::create_dir_all(root.join("boot")).unwrap();
        std::fs::create_dir_all(root.join("var/lib/wright/parts")).unwrap();
        std::fs::create_dir_all(root.join("var/tmp/wright/workshop")).unwrap();
        std::fs::write(root.join("boot/vmlinuz"), b"kernel").unwrap();
        std::fs::write(root.join("boot/initramfs.img"), b"initramfs").unwrap();
        std::fs::write(root.join("var/lib/wright/parts/part"), b"part").unwrap();
        SystemManifest {
            format: SYSTEM_MANIFEST_FORMAT,
            name: "rescue".into(),
            version: "1".into(),
            arch: "x86_64".into(),
            wright_version: "test".into(),
            built_at: "now".into(),
            plans: vec![],
            provides: vec![],
            boot: Some(BootManifest {
                kernel: Some("/boot/vmlinuz".into()),
                initramfs: vec!["/boot/initramfs.img".into()],
                ..Default::default()
            }),
        }
        .save(&root)
        .unwrap();
        root
    }

    #[tokio::test]
    async fn squashfs_excludes_build_state_and_writes_manifest() {
        let temp = tempfile::tempdir().unwrap();
        let root = staged_root(temp.path());
        let output = temp.path().join("rootfs.squashfs");
        let tools = ImageTools {
            mksquashfs: fake_tool(
                temp.path(),
                "mksquashfs",
                r#"printf '%s\n' "$@" > "${0}.args"; printf squashfs > "$2""#,
            ),
            grub_mkrescue: PathBuf::from("/bin/true"),
        };
        let outcome = execute_image(ImageRequest {
            root: root.clone(),
            output: output.clone(),
            format: ImageFormat::Squashfs,
            label: "WRIGHT_LIVE".into(),
            keep_build_state: false,
            manifest: None,
            dry_run: false,
            force: false,
            tools: tools.clone(),
        })
        .await
        .unwrap();

        assert!(output.is_file());
        assert!(outcome.manifest.is_file());
        let args = std::fs::read_to_string(format!("{}.args", tools.mksquashfs.display())).unwrap();
        assert!(args.contains("-e"));
        assert!(args.contains("var/lib/wright/parts"));
        assert!(args.contains("var/tmp/wright/workshop"));
        let manifest = std::fs::read_to_string(outcome.manifest).unwrap();
        assert!(manifest.contains("output_sha256"));
        assert!(manifest.contains("rescue"));
    }

    #[tokio::test]
    async fn iso_contains_grub_menu_and_live_rootfs() {
        let temp = tempfile::tempdir().unwrap();
        let root = staged_root(temp.path());
        let output = temp.path().join("rescue.iso");
        let mksquashfs = fake_tool(temp.path(), "mksquashfs", r#"printf squashfs > "$2""#);
        let grub = fake_tool(
            temp.path(),
            "grub-mkrescue",
            r#"iso=""; out=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    -o) out="$2"; shift 2 ;;
    --volid) shift 2 ;;
    *) iso="$1"; shift ;;
  esac
done
cp -a "$iso" "${0}.tree"
printf iso > "$out"
"#,
        );
        let outcome = execute_image(ImageRequest {
            root,
            output: output.clone(),
            format: ImageFormat::Iso,
            label: "RESCUE".into(),
            keep_build_state: false,
            manifest: None,
            dry_run: false,
            force: false,
            tools: ImageTools {
                mksquashfs,
                grub_mkrescue: grub.clone(),
            },
        })
        .await
        .unwrap();

        assert!(output.is_file());
        assert!(outcome.manifest.is_file());
        let tree = PathBuf::from(format!("{}.tree", grub.display()));
        let grub_cfg = std::fs::read_to_string(tree.join("boot/grub/grub.cfg")).unwrap();
        assert!(grub_cfg.contains("/boot/vmlinuz"));
        assert!(grub_cfg.contains("root=live:CDLABEL=RESCUE"));
        assert!(tree.join("LiveOS/rootfs.squashfs").is_file());
    }

    #[tokio::test]
    async fn output_must_be_outside_the_source_root() {
        let temp = tempfile::tempdir().unwrap();
        let root = staged_root(temp.path());
        let error = execute_image(ImageRequest {
            root: root.clone(),
            output: root.join("rescue.iso"),
            format: ImageFormat::Squashfs,
            label: "X".into(),
            keep_build_state: false,
            manifest: None,
            dry_run: false,
            force: false,
            tools: ImageTools::default(),
        })
        .await
        .unwrap_err();
        assert!(
            format!("{error}").contains("outside the source root"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn dry_run_does_not_create_output_or_manifest() {
        let temp = tempfile::tempdir().unwrap();
        let root = staged_root(temp.path());
        let output = temp.path().join("rescue.iso");
        let mksquashfs = fake_tool(temp.path(), "mksquashfs", r#"printf tool > "$2""#);
        let grub = fake_tool(temp.path(), "grub-mkrescue", r#"echo tool > "$0.ran""#);
        execute_image(ImageRequest {
            root,
            output: output.clone(),
            format: ImageFormat::Iso,
            label: "DRY".into(),
            keep_build_state: false,
            manifest: None,
            dry_run: true,
            force: false,
            tools: ImageTools {
                mksquashfs: mksquashfs.clone(),
                grub_mkrescue: grub.clone(),
            },
        })
        .await
        .unwrap();
        assert!(!output.exists());
        assert!(!output.with_extension("iso.wright-image.toml").exists());
        assert!(!PathBuf::from(format!("{}.ran", grub.display())).exists());
    }

    #[tokio::test]
    async fn existing_output_requires_force() {
        let temp = tempfile::tempdir().unwrap();
        let root = staged_root(temp.path());
        let output = temp.path().join("rescue.squashfs");
        std::fs::write(&output, b"old").unwrap();
        let request = ImageRequest {
            root: root.clone(),
            output: output.clone(),
            format: ImageFormat::Squashfs,
            label: "X".into(),
            keep_build_state: false,
            manifest: None,
            dry_run: false,
            force: false,
            tools: ImageTools {
                mksquashfs: fake_tool(temp.path(), "mksquashfs", r#"printf squashfs > "$2""#),
                grub_mkrescue: PathBuf::from("/bin/true"),
            },
        };
        let error = execute_image(request.clone()).await.unwrap_err();
        assert!(format!("{error}").contains("--force"), "{error}");
        assert_eq!(std::fs::read(&output).unwrap(), b"old");

        let mut forced = request;
        forced.force = true;
        execute_image(forced).await.unwrap();
        assert_eq!(std::fs::read(&output).unwrap(), b"squashfs");
    }

    #[tokio::test]
    async fn iso_requires_a_complete_boot_contract() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("root");
        std::fs::create_dir_all(root.join("var/lib/wright")).unwrap();
        SystemManifest {
            format: SYSTEM_MANIFEST_FORMAT,
            name: "no-boot".into(),
            version: "1".into(),
            arch: "x86_64".into(),
            wright_version: "test".into(),
            built_at: "now".into(),
            plans: vec![],
            provides: vec![],
            boot: None,
        }
        .save(&root)
        .unwrap();

        let error = execute_image(ImageRequest {
            root,
            output: temp.path().join("rescue.iso"),
            format: ImageFormat::Iso,
            label: "X".into(),
            keep_build_state: false,
            manifest: None,
            dry_run: false,
            force: false,
            tools: ImageTools::default(),
        })
        .await
        .unwrap_err();
        assert!(format!("{error}").contains("boot"), "{error}");
    }
}
