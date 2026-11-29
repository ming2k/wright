//! Folio manifest — a declarative list of plans that form a coherent system.
//!
//! A folio is a pure manifest: it names plans, externals assumed to be on
//! the target system, and optional post-launch hooks.  `wright launch`
//! reads a folio, resolves the named plans, builds them, and installs the
//! outputs into a target root.
//!
//! Folios live in plan roots at `<root>/folios/<name>.toml` and resolve with
//! the same precedence as plans: the first root that has one wins (ADR-0067).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Result, WrightError};

/// Top-level folio manifest. Loaded from `<name>.toml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FolioManifest {
    pub folio: FolioMeta,

    /// Externals the target is expected to provide.
    #[serde(default, rename = "provide")]
    pub provides: Vec<FolioProvide>,

    /// Hooks executed after all plans are built and deployed.
    #[serde(default, rename = "hook")]
    pub hooks: Vec<Hook>,

    /// Optional boot contract. When present, launch verifies that every
    /// declared artifact exists inside the target before reporting success.
    #[serde(default)]
    pub boot: Option<BootManifest>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FolioMeta {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub plans: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FolioProvide {
    pub name: String,
    pub version: String,
}

/// A shell script executed at a fixed stage of `wright launch`.
///
/// `post-launch` hooks run on the host with `$WRIGHT_ROOT` and `$ROOT` set to
/// the target root. They are for host-side orchestration only.
///
/// `finalize` hooks run inside the target root (chroot) after every plan has
/// been deployed. They are the place for bootloader installation, initramfs
/// generation, fstab writing, and other operations that must execute with the
/// target's own tools. Both stages are unsandboxed with the privileges of the
/// `wright` process; `finalize` additionally requires root.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hook {
    pub stage: HookStage,
    pub script: String,
    /// Wall-clock limit in seconds. Defaults to ten minutes.
    #[serde(default = "default_hook_timeout")]
    pub timeout: u64,
    /// When true (the default), a successful run is recorded against the hook
    /// script and the installed plan set, and is skipped on a converged rerun.
    /// Set to false for hooks that must run on every launch.
    #[serde(default = "default_true")]
    pub once: bool,
}

fn default_hook_timeout() -> u64 {
    600
}

fn default_true() -> bool {
    true
}

/// Supported hook stages. Unknown values are a parse error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HookStage {
    /// Runs after every plan in the folio has been built, sealed, and
    /// deployed into the target root. Executes on the host with `$ROOT` set.
    PostLaunch,
    /// Runs inside the target root after all plans are deployed. Executes with
    /// the target's own `/bin/sh`, `/dev`, `/proc`, and `/sys`.
    Finalize,
}

/// A boot contract for a target that is expected to boot on its own.
///
/// Paths are absolute inside the target root. `kernel` and every `initramfs`
/// entry must be non-empty regular files; `bootloader` and `required_paths`
/// may be files or directories. Launch refuses to report success when a
/// declared artifact is missing or empty.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BootManifest {
    #[serde(default)]
    pub kernel: Option<String>,
    #[serde(default)]
    pub initramfs: Vec<String>,
    #[serde(default)]
    pub bootloader: Option<String>,
    #[serde(default)]
    pub required_paths: Vec<String>,
    #[serde(default)]
    pub cmdline: Option<String>,
}

impl BootManifest {
    fn target_path(root: &Path) -> PathBuf {
        root.join("etc/wright/boot.toml")
    }

    /// Load the contract stored in a launched target, if any.
    pub fn load_from_target(root: &Path) -> Result<Option<Self>> {
        let path = Self::target_path(root);
        if !path.is_file() {
            return Ok(None);
        }
        let raw = std::fs::read_to_string(&path).map_err(|e| {
            WrightError::context(
                format!("failed to read boot contract {}", path.display()),
                e,
            )
        })?;
        let manifest: Self = toml::from_str(&raw).map_err(|e| {
            WrightError::context(format!("invalid boot contract {}", path.display()), e)
        })?;
        Ok(Some(manifest))
    }

    /// Persist this contract inside the target.
    pub fn save_to_target(&self, root: &Path) -> Result<()> {
        let path = Self::target_path(root);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                WrightError::context(
                    format!(
                        "failed to create boot contract directory {}",
                        parent.display()
                    ),
                    e,
                )
            })?;
        }
        let content = toml::to_string_pretty(self)
            .map_err(|e| WrightError::context("serialize boot contract", e))?;
        std::fs::write(&path, content).map_err(|e| {
            WrightError::context(
                format!("failed to write boot contract {}", path.display()),
                e,
            )
        })
    }

    /// Remove a stale contract from a target.
    pub fn remove_from_target(root: &Path) -> Result<()> {
        let path = Self::target_path(root);
        if path.exists() {
            std::fs::remove_file(&path).map_err(|e| {
                WrightError::context(
                    format!("failed to remove boot contract {}", path.display()),
                    e,
                )
            })?;
        }
        Ok(())
    }

    /// Return one message per unsatisfied requirement. An empty vector means
    /// the contract holds.
    pub fn verify(&self, root: &Path) -> Vec<String> {
        let mut issues = Vec::new();
        let entries = self.required_entries();
        if entries.is_empty() {
            return vec![
                "[boot] declares no kernel, initramfs, bootloader, or required_paths".to_string(),
            ];
        }
        for (path, must_be_file) in entries {
            if !path.starts_with('/') {
                issues.push(format!(
                    "{path}: boot contract paths must be absolute inside the target"
                ));
                continue;
            }
            let relative = path.trim_start_matches('/');
            if relative.is_empty() {
                issues.push("empty path in [boot]".to_string());
                continue;
            }
            let full = root.join(relative);
            match std::fs::metadata(&full) {
                Ok(meta) if must_be_file && !meta.is_file() => {
                    issues.push(format!("{path}: expected a file"));
                }
                Ok(meta) if must_be_file && meta.len() == 0 => {
                    issues.push(format!("{path}: file is empty"));
                }
                Ok(_) => {}
                Err(e) => issues.push(format!("{path}: {e}")),
            }
        }
        issues
    }

    /// Every path the contract requires, with whether it must be a non-empty
    /// regular file (kernel/initramfs) or may be a directory (ESP, boot tree).
    pub fn required_entries(&self) -> Vec<(&str, bool)> {
        let mut entries = Vec::new();
        if let Some(kernel) = self.kernel.as_deref() {
            entries.push((kernel, true));
        }
        for initramfs in &self.initramfs {
            entries.push((initramfs.as_str(), true));
        }
        if let Some(bootloader) = self.bootloader.as_deref() {
            entries.push((bootloader, false));
        }
        for path in &self.required_paths {
            entries.push((path.as_str(), false));
        }
        entries
    }
}

impl FolioManifest {
    /// Read and parse a folio manifest from disk.
    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path).map_err(|e| {
            WrightError::context(format!("failed to read folio {}", path.display()), e)
        })?;
        Self::parse(&raw).map_err(|e| {
            WrightError::context(format!("invalid folio manifest in {}", path.display()), e)
        })
    }

    /// Parse a folio manifest from a string.
    pub fn parse(content: &str) -> Result<Self> {
        toml::from_str(content).map_err(|e| WrightError::context("invalid folio manifest", e))
    }
}

/// Whether `name` is a valid folio name: the flat plan-name rule
/// (`[a-z0-9][a-z0-9._+-]*`). Checked before a name is joined into a path.
pub fn is_valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._+-".contains(c))
}

/// Locate a folio manifest by name across ordered search dirs.
///
/// Returns the first `<dir>/<name>.toml` that exists; `None` for a name that
/// is not a valid folio name.
pub fn find(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    if !is_valid_name(name) {
        return None;
    }
    dirs.iter()
        .map(|dir| dir.join(format!("{name}.toml")))
        .find(|path| path.is_file())
}

/// The result of expanding a target list against the available folios.
#[derive(Debug, Default, Clone)]
pub struct Expansion {
    /// Plan names to build, in target-list order.
    pub plans: Vec<String>,
    /// Provides collected from every referenced folio.
    pub provides: Vec<FolioProvide>,
    /// Hooks collected from every referenced folio.
    pub hooks: Vec<Hook>,
    /// Boot contract collected from a folio, if one was declared.
    pub boot: Option<BootManifest>,
}

/// Expand `@folio` references in `targets` into their constituent plan names.
///
/// Non-prefixed entries pass through unchanged.  Entries prefixed with `@`
/// are looked up in `folio_dirs` and replaced with the folio's `plans`,
/// while their `[[provide]]` and `[[hook]]` blocks are accumulated. A folio
/// file must declare the name it is referenced by.
pub fn expand(targets: &[String], folio_dirs: &[PathBuf]) -> Result<Expansion> {
    let mut out = Expansion::default();
    for target in targets {
        match target.strip_prefix('@') {
            Some(name) => {
                if !is_valid_name(name) {
                    return Err(err(format!(
                        "invalid folio name '@{name}': must match [a-z0-9][a-z0-9._+-]*"
                    )));
                }
                let path = find(name, folio_dirs).ok_or_else(|| {
                    err(format!(
                        "folio '{}' not found in: {}",
                        name,
                        folio_dirs
                            .iter()
                            .map(|p| p.display().to_string())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                })?;
                let manifest = FolioManifest::load(&path)?;
                if manifest.folio.name != name {
                    return Err(err(format!(
                        "{} declares folio name '{}', expected '{name}'",
                        path.display(),
                        manifest.folio.name
                    )));
                }
                out.plans.extend(manifest.folio.plans);
                out.provides.extend(manifest.provides);
                out.hooks.extend(manifest.hooks);
                if let Some(boot) = manifest.boot {
                    if out.boot.is_some() {
                        return Err(err(
                            "multiple folios declare a [boot] contract; exactly one is allowed"
                                .to_string(),
                        ));
                    }
                    out.boot = Some(boot);
                }
            }
            None => out.plans.push(target.clone()),
        }
    }
    Ok(out)
}

fn err(msg: String) -> WrightError {
    WrightError::PartError(msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minimal_manifest() {
        let m = FolioManifest::parse(
            r#"
[folio]
name = "core"
version = "1"
plans = ["glibc", "bash"]
"#,
        )
        .unwrap();
        assert_eq!(m.folio.name, "core");
        assert_eq!(m.folio.plans, vec!["glibc", "bash"]);
        assert!(m.provides.is_empty());
        assert!(m.hooks.is_empty());
    }

    #[test]
    fn parses_full_manifest() {
        let m = FolioManifest::parse(
            r#"
[folio]
name = "base"
version = "2026.05"
description = "Base system"
plans = ["glibc", "bash", "coreutils"]

[[provide]]
name = "linux"
version = "6.12.0"

[[hook]]
stage = "post-launch"
script = "ln -s /etc/sv/sshd $ROOT/var/service/sshd"
"#,
        )
        .unwrap();
        assert_eq!(m.folio.plans.len(), 3);
        assert_eq!(m.provides.len(), 1);
        assert_eq!(m.hooks.len(), 1);
        assert_eq!(m.hooks[0].stage, HookStage::PostLaunch);
    }

    #[test]
    fn rejects_unknown_top_level_table() {
        let err = FolioManifest::parse(
            r#"
[folio]
name = "x"
version = "1"

[config]
hostname = "old"
"#,
        )
        .unwrap_err();
        assert!(format!("{err}").contains("config"), "{err}");
    }

    #[test]
    fn rejects_unknown_hook_stage() {
        let err = FolioManifest::parse(
            r#"
[folio]
name = "x"
version = "1"

[[hook]]
stage = "pre-launch"
script = "true"
"#,
        )
        .unwrap_err();
        assert!(format!("{err}").contains("pre-launch"), "{err}");
    }

    #[test]
    fn parses_boot_contract_and_hook_defaults() {
        let manifest = FolioManifest::parse(
            r#"
[folio]
name = "rescue"
version = "1"
plans = ["base"]

[boot]
kernel = "/boot/vmlinuz"
initramfs = ["/boot/initramfs.img"]
bootloader = "/boot/efi"
required_paths = ["/etc/fstab"]
cmdline = "quiet"

[[hook]]
stage = "finalize"
script = "grub-install"
"#,
        )
        .unwrap();
        let boot = manifest.boot.unwrap();
        assert_eq!(boot.kernel.as_deref(), Some("/boot/vmlinuz"));
        assert_eq!(boot.initramfs, vec!["/boot/initramfs.img"]);
        assert_eq!(manifest.hooks[0].stage, HookStage::Finalize);
        assert!(manifest.hooks[0].once, "hooks run once by default");
        assert_eq!(manifest.hooks[0].timeout, 600);
    }

    #[test]
    fn boot_contract_verifies_files_directories_and_emptiness() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("boot/efi")).unwrap();
        std::fs::create_dir_all(root.join("etc")).unwrap();
        std::fs::write(root.join("boot/vmlinuz"), b"kernel").unwrap();
        std::fs::write(root.join("etc/fstab"), b"fstab").unwrap();

        let boot = BootManifest {
            kernel: Some("/boot/vmlinuz".into()),
            initramfs: vec!["/boot/initramfs.img".into()],
            bootloader: Some("/boot/efi".into()),
            required_paths: vec!["/etc/fstab".into()],
            cmdline: None,
        };
        let issues = boot.verify(root);
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert!(issues[0].contains("initramfs.img"));

        std::fs::write(root.join("boot/initramfs.img"), b"").unwrap();
        let issues = boot.verify(root);
        assert!(issues.iter().any(|issue| issue.contains("empty")));

        boot.save_to_target(root).unwrap();
        assert_eq!(
            BootManifest::load_from_target(root)
                .unwrap()
                .unwrap()
                .kernel,
            boot.kernel
        );
        BootManifest::remove_from_target(root).unwrap();
        assert!(BootManifest::load_from_target(root).unwrap().is_none());
    }

    #[test]
    fn expands_plain_and_folio_targets() {
        use std::fs;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        fs::write(
            dir.join("core.toml"),
            r#"
[folio]
name = "core"
version = "1"
plans = ["a", "b"]

[[provide]]
name = "linux"
version = "6.0"
"#,
        )
        .unwrap();

        let exp = expand(
            &["@core".to_string(), "c".to_string()],
            std::slice::from_ref(&dir),
        )
        .unwrap();
        assert_eq!(exp.plans, vec!["a", "b", "c"]);
        assert_eq!(exp.provides.len(), 1);
    }

    #[test]
    fn earlier_dir_wins_and_names_are_checked() {
        use std::fs;
        let tmp = tempfile::tempdir().unwrap();
        let high = tmp.path().join("high");
        let low = tmp.path().join("low");
        fs::create_dir_all(&high).unwrap();
        fs::create_dir_all(&low).unwrap();
        let folio = |name: &str, plan: &str| {
            format!("[folio]\nname = \"{name}\"\nversion = \"1\"\nplans = [\"{plan}\"]\n")
        };
        fs::write(high.join("core.toml"), folio("core", "from-high")).unwrap();
        fs::write(low.join("core.toml"), folio("core", "from-low")).unwrap();
        fs::write(low.join("liar.toml"), folio("other", "x")).unwrap();
        let dirs = [high, low];

        let exp = expand(&["@core".to_string()], &dirs).unwrap();
        assert_eq!(exp.plans, ["from-high"]);

        let mismatch = expand(&["@liar".to_string()], &dirs).unwrap_err();
        assert!(
            mismatch.to_string().contains("expected 'liar'"),
            "{mismatch}"
        );

        for bad in ["@../core", "@Core", "@", "@.hidden"] {
            let e = expand(&[bad.to_string()], &dirs).unwrap_err();
            assert!(e.to_string().contains("invalid folio name"), "{bad}: {e}");
        }
        assert!(find("../core", &dirs).is_none());
    }
}
