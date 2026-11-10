//! Safe archive creation and extraction used by parts and source inputs.

use std::io::Read;
use std::path::{Component, Path};

#[cfg(unix)]
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};

use sha2::{Digest, Sha256};

use crate::error::{Result, WrightError};
use tracing::warn;

/// Canonicalize directory permissions for package archives and deployment.
///
/// Ensures all directories are traversable and readable by all users (`0o755`),
/// preserving special bits (setuid `0o4000`, setgid `0o2000`, sticky `0o1000`).
/// If sticky bit is set (like `/tmp`), preserves permissions (e.g. `0o1777`).
/// Strips unwanted group and other write bits on non-sticky directories.
#[inline]
pub fn canonicalize_dir_mode(raw_mode: u32) -> u32 {
    let special = raw_mode & 0o7000;
    if special & 0o1000 != 0 {
        raw_mode | 0o755
    } else {
        special | 0o755
    }
}

/// Canonicalize regular file permissions for package archives and deployment.
///
/// Follows standard packaging conventions (e.g. Arch `makepkg`, Debian `dpkg`):
/// - Preserves special bits (setuid `0o4000`, setgid `0o2000`, sticky `0o1000`).
/// - If the file is executable (`raw_mode & 0o111 != 0`), normalizes to `0o755` (rwxr-xr-x).
/// - If non-executable, normalizes to `0o644` (rw-r--r--).
/// - Strips group and other write bits.
#[inline]
pub fn canonicalize_file_mode(raw_mode: u32) -> u32 {
    let special = raw_mode & 0o7000;
    let base = if raw_mode & 0o111 != 0 { 0o755 } else { 0o644 };
    special | base
}

/// A reader that computes a SHA-256 hash of every byte read through it.
struct HashingReader<R: Read> {
    inner: R,
    hasher: Sha256,
}

impl<R: Read> HashingReader<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
        }
    }

    fn finalize(self) -> String {
        format!("{:x}", self.hasher.finalize())
    }
}

impl<R: Read> Read for HashingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.hasher.update(&buf[..n]);
        Ok(n)
    }
}

/// SHA-256 of a sealed archive's bytes — the same value install records as a
/// part's `part_hash`. Used by `wright doctor --repair` to restore that column from
/// the inventory without re-extracting the archive.
pub fn archive_sha256(path: &Path) -> Result<String> {
    let file = std::fs::File::open(path)
        .map_err(|e| WrightError::context(format!("failed to open {}", path.display()), e))?;
    let mut reader = HashingReader::new(std::io::BufReader::new(file));
    let mut sink = std::io::sink();
    std::io::copy(&mut reader, &mut sink)
        .map_err(|e| WrightError::context(format!("failed to hash {}", path.display()), e))?;
    Ok(reader.finalize())
}

/// Create a tar.zst archive from a directory.
/// Handles symlinks by archiving them as symlinks (not following them).
///
/// The archive is written to a temporary sibling and renamed over
/// `output_path`, so an existing file at that path is **replaced**, never
/// rewritten in place. This is not a nicety: a sealed archive is hard-linked
/// into the content-addressed store (`BuildCache::store`), and two builds of
/// the same plan version produce the same archive name but different bytes.
/// Reusing the inode would silently mutate the *previous* cache entry, leaving
/// a content-addressed store that hands back the wrong archive for its own key
/// — and, because the version triple matches, no downstream check notices.
/// The rename also means a reader never observes a half-written archive.
pub fn create_tar_zst(source_dir: &Path, output_path: &Path) -> Result<()> {
    let staged = StagedOutput::begin(output_path)?;
    let file = std::fs::File::create(staged.path()).map_err(|e| {
        WrightError::context(format!("failed to create {}", staged.path().display()), e)
    })?;

    let encoder = zstd::Encoder::new(file, 3)
        .map_err(|e| WrightError::context("zstd encoder init failed", e))?;

    let mut tar_builder = tar::Builder::new(encoder);
    tar_builder.follow_symlinks(false);

    for entry in walkdir::WalkDir::new(source_dir).sort_by_file_name() {
        let entry = entry.map_err(|e| WrightError::context("failed to walk directory", e))?;
        let full_path = entry.path();
        let raw_rel_path = full_path.strip_prefix(source_dir).unwrap_or(full_path);
        // The root entry itself produces an empty relative path — skip silently.
        if raw_rel_path == std::path::Path::new("") {
            continue;
        }
        let Some(rel_path) = normalize_part_path(raw_rel_path) else {
            warn!(
                event = "compress.unsafe_path_skipped",
                path = %raw_rel_path.display(),
                source = %full_path.display(),
                "Skipping unsafe archive path"
            );
            continue;
        };

        let metadata = entry.path().symlink_metadata().map_err(|e| {
            WrightError::context(
                format!("failed to read metadata for {}", full_path.display()),
                e,
            )
        })?;

        if metadata.is_symlink() {
            let target = std::fs::read_link(full_path).map_err(|e| {
                WrightError::context(format!("failed to read symlink {}", full_path.display()), e)
            })?;
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_size(0);
            header.set_mode(0o777);
            header.set_mtime(
                metadata
                    .modified()
                    .map(|t| {
                        t.duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs()
                    })
                    .unwrap_or(0),
            );
            tar_builder
                .append_link(&mut header, &rel_path, &target)
                .map_err(|e| WrightError::context("tar append symlink failed", e))?;
        } else if metadata.is_dir() {
            let mut header = tar::Header::new_gnu();
            header.set_metadata(&metadata);
            header.set_entry_type(tar::EntryType::Directory);
            header.set_size(0);
            #[cfg(unix)]
            {
                let mode = canonicalize_dir_mode(metadata.mode());
                header.set_mode(mode);
            }
            #[cfg(not(unix))]
            {
                header.set_mode(0o755);
            }
            header.set_cksum();
            tar_builder
                .append_data(&mut header, &rel_path, &mut std::io::empty())
                .map_err(|e| WrightError::context("tar append dir failed", e))?;
        } else {
            // The tar crate's append_path_with_name passes the absolute source path
            // to append_special for device/FIFO entries, ignoring the archive name.
            // Handle special files explicitly to avoid that bug.
            #[cfg(unix)]
            {
                let file_type = metadata.file_type();
                if file_type.is_socket() {
                    // Sockets cannot be archived.
                    warn!(
                        event = "compress.socket_skipped",
                        path = %rel_path.display(),
                        "Skipping socket in archive"
                    );
                } else if file_type.is_fifo()
                    || file_type.is_char_device()
                    || file_type.is_block_device()
                {
                    let mut header = tar::Header::new_gnu();
                    header.set_path(&rel_path).map_err(|e| {
                        WrightError::context(
                            format!("tar set path failed for {}", rel_path.display()),
                            e,
                        )
                    })?;
                    header.set_mode(metadata.mode());
                    header.set_uid(metadata.uid() as u64);
                    header.set_gid(metadata.gid() as u64);
                    header.set_size(0);
                    header.set_mtime(
                        metadata
                            .modified()
                            .map(|t| {
                                t.duration_since(std::time::UNIX_EPOCH)
                                    .unwrap_or_default()
                                    .as_secs()
                            })
                            .unwrap_or(0),
                    );
                    if file_type.is_fifo() {
                        header.set_entry_type(tar::EntryType::Fifo);
                    } else {
                        let dev_id = metadata.rdev();
                        let dev_major =
                            ((dev_id >> 32) & 0xffff_f000) | ((dev_id >> 8) & 0x0000_0fff);
                        let dev_minor = ((dev_id >> 12) & 0xffff_ff00) | (dev_id & 0x0000_00ff);
                        if file_type.is_char_device() {
                            header.set_entry_type(tar::EntryType::Char);
                        } else {
                            header.set_entry_type(tar::EntryType::Block);
                        }
                        header
                            .set_device_major(dev_major as u32)
                            .map_err(|e| WrightError::context("tar set device major failed", e))?;
                        header
                            .set_device_minor(dev_minor as u32)
                            .map_err(|e| WrightError::context("tar set device minor failed", e))?;
                    }
                    header.set_cksum();
                    tar_builder.append(&header, std::io::empty()).map_err(|e| {
                        WrightError::context(
                            format!("tar append special failed for {}", rel_path.display()),
                            e,
                        )
                    })?;
                } else {
                    #[cfg(unix)]
                    {
                        let mut file = std::fs::File::open(full_path).map_err(|e| {
                            WrightError::context(
                                format!("failed to open file {}", full_path.display()),
                                e,
                            )
                        })?;
                        let mut header = tar::Header::new_gnu();
                        header.set_metadata(&metadata);
                        header.set_entry_type(tar::EntryType::Regular);
                        header.set_size(metadata.len());
                        let mode = canonicalize_file_mode(metadata.mode());
                        header.set_mode(mode);
                        header.set_cksum();
                        tar_builder
                            .append_data(&mut header, &rel_path, &mut file)
                            .map_err(|e| WrightError::context("tar append file failed", e))?;
                    }
                    #[cfg(not(unix))]
                    {
                        tar_builder
                            .append_path_with_name(full_path, &rel_path)
                            .map_err(|e| WrightError::context("tar append file failed", e))?;
                    }
                }
            }
            #[cfg(not(unix))]
            {
                tar_builder
                    .append_path_with_name(full_path, &rel_path)
                    .map_err(|e| WrightError::context("tar append file failed", e))?;
            }
        }
    }

    let encoder = tar_builder
        .into_inner()
        .map_err(|e| WrightError::context("tar finalize failed", e))?;

    encoder
        .finish()
        .map_err(|e| WrightError::context("zstd finish failed", e))?;

    staged.commit()
}

/// A file being written next to its final destination, published by rename.
///
/// Abandoning the value (early return, `?`, panic) removes the temporary file
/// rather than leaving it behind for the next seal to trip over.
struct StagedOutput {
    tmp: std::path::PathBuf,
    dest: std::path::PathBuf,
}

impl StagedOutput {
    fn begin(dest: &Path) -> Result<Self> {
        let parent = dest.parent().unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent).map_err(|e| {
            WrightError::context(format!("failed to create {}", parent.display()), e)
        })?;
        let name = dest
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "archive".to_string());
        let tmp = parent.join(format!(".{name}.staged-{}", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        Ok(Self {
            tmp,
            dest: dest.to_path_buf(),
        })
    }

    fn path(&self) -> &Path {
        &self.tmp
    }

    fn commit(self) -> Result<()> {
        std::fs::rename(&self.tmp, &self.dest).map_err(|e| {
            WrightError::context(
                format!(
                    "failed to publish archive {} -> {}",
                    self.tmp.display(),
                    self.dest.display()
                ),
                e,
            )
        })
    }
}

impl Drop for StagedOutput {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.tmp);
    }
}

/// Normalize a filesystem path into a safe, relative path for archive entry names.
fn normalize_part_path(path: &Path) -> Option<std::path::PathBuf> {
    let mut normalized = std::path::PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Normal(seg) => normalized.push(seg),
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => {}
            Component::ParentDir => return None,
        }
    }
    if normalized.as_os_str().is_empty() {
        None
    } else {
        Some(normalized)
    }
}

/// Extract a tar.zst archive to a directory.
pub fn extract_tar_zst(part_path: &Path, dest_dir: &Path) -> Result<()> {
    let file = std::fs::File::open(part_path)
        .map_err(|e| WrightError::context(format!("failed to open {}", part_path.display()), e))?;

    let decoder = zstd::Decoder::new(file)
        .map_err(|e| WrightError::context("zstd decoder init failed", e))?;

    let archive = tar::Archive::new(decoder);
    unpack_tar_safely(archive, dest_dir)?;

    Ok(())
}

/// Extract a tar.zst archive and return the SHA-256 hash of the archive file,
/// computed in a single streaming pass (no separate re-read).
pub fn extract_tar_zst_hashed(part_path: &Path, dest_dir: &Path) -> Result<String> {
    let file = std::fs::File::open(part_path)
        .map_err(|e| WrightError::context(format!("failed to open {}", part_path.display()), e))?;

    let mut hashing_reader = HashingReader::new(file);
    {
        let decoder = zstd::Decoder::new(&mut hashing_reader)
            .map_err(|e| WrightError::context("zstd decoder init failed", e))?;
        let archive = tar::Archive::new(decoder);
        unpack_tar_safely(archive, dest_dir)?;
    }

    Ok(hashing_reader.finalize())
}

/// Generic extraction function that supports .tar.gz, .tar.xz, .tar.bz2, .tar.zst, .tar.lz, and .zip
pub fn extract_part(part_path: &Path, dest_dir: &Path) -> Result<()> {
    let filename = part_path.file_name().and_then(|s| s.to_str()).unwrap_or("");

    if filename.ends_with(".tar.zst") {
        extract_tar_zst(part_path, dest_dir)
    } else if filename.ends_with(".tar.gz") || filename.ends_with(".tgz") {
        extract_tar_gz(part_path, dest_dir)
    } else if filename.ends_with(".tar.xz") {
        extract_tar_xz(part_path, dest_dir)
    } else if filename.ends_with(".tar.bz2") {
        extract_tar_bz2(part_path, dest_dir)
    } else if filename.ends_with(".tar.lz") {
        extract_tar_lz(part_path, dest_dir)
    } else if filename.ends_with(".zip") {
        extract_zip(part_path, dest_dir)
    } else {
        Err(WrightError::PartError(format!(
            "unsupported archive format: {}",
            filename
        )))
    }
}

pub fn extract_tar_gz(part_path: &Path, dest_dir: &Path) -> Result<()> {
    use flate2::read::GzDecoder;
    let file = std::fs::File::open(part_path).map_err(WrightError::IoError)?;
    let decoder = GzDecoder::new(file);
    let archive = tar::Archive::new(decoder);
    unpack_tar_safely(archive, dest_dir)?;
    Ok(())
}

pub fn extract_tar_bz2(part_path: &Path, dest_dir: &Path) -> Result<()> {
    use bzip2::read::BzDecoder;
    let file = std::fs::File::open(part_path).map_err(WrightError::IoError)?;
    let decoder = BzDecoder::new(file);
    let archive = tar::Archive::new(decoder);
    unpack_tar_safely(archive, dest_dir)?;
    Ok(())
}

pub fn extract_tar_xz(part_path: &Path, dest_dir: &Path) -> Result<()> {
    use xz2::read::XzDecoder;
    let file = std::fs::File::open(part_path).map_err(WrightError::IoError)?;
    let decoder = XzDecoder::new(file);
    let archive = tar::Archive::new(decoder);
    unpack_tar_safely(archive, dest_dir)?;
    Ok(())
}

pub fn extract_tar_lz(part_path: &Path, dest_dir: &Path) -> Result<()> {
    use lzma_rust::LzipReader;
    let file = std::fs::File::open(part_path).map_err(WrightError::IoError)?;
    let decoder = LzipReader::new(file);
    let archive = tar::Archive::new(decoder);
    unpack_tar_safely(archive, dest_dir)?;
    Ok(())
}

pub fn extract_zip(part_path: &Path, dest_dir: &Path) -> Result<()> {
    let file = std::fs::File::open(part_path)
        .map_err(|e| WrightError::context(format!("failed to open {}", part_path.display()), e))?;

    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| WrightError::context("failed to read zip archive", e))?;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| WrightError::context("failed to read zip entry", e))?;

        let raw_path = match entry.enclosed_name() {
            Some(p) => p.to_owned(),
            None => {
                let entry_name = entry
                    .name()
                    .map(|name| name.into_owned())
                    .unwrap_or_else(|_| "<invalid>".to_string());
                warn!(
                    event = "compress.unsafe_zip_entry_skipped",
                    entry_name = %entry_name,
                    "Skipping unsafe zip entry"
                );
                continue;
            }
        };

        if !is_path_safe(&raw_path) {
            return Err(WrightError::PartError(format!(
                "unsafe path in zip archive: {}",
                raw_path.display()
            )));
        }

        let out_path = dest_dir.join(&raw_path);

        if entry.is_dir() {
            std::fs::create_dir_all(&out_path).map_err(|e| {
                WrightError::context(
                    format!("failed to create directory {}", out_path.display()),
                    e,
                )
            })?;
            #[cfg(unix)]
            {
                let mode = entry
                    .unix_mode()
                    .map(canonicalize_dir_mode)
                    .unwrap_or(0o755);
                let _ = std::fs::set_permissions(&out_path, std::fs::Permissions::from_mode(mode));
            }
        } else {
            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    WrightError::context(
                        format!("failed to create parent directory {}", parent.display()),
                        e,
                    )
                })?;
                #[cfg(unix)]
                {
                    let _ =
                        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o755));
                }
            }

            let mut outfile = std::fs::File::create(&out_path).map_err(|e| {
                WrightError::context(format!("failed to create file {}", out_path.display()), e)
            })?;

            std::io::copy(&mut entry, &mut outfile).map_err(|e| {
                WrightError::context(format!("failed to extract {}", raw_path.display()), e)
            })?;

            #[cfg(unix)]
            {
                if let Some(mode) = entry.unix_mode() {
                    let sanitized = canonicalize_file_mode(mode);
                    let _ = std::fs::set_permissions(
                        &out_path,
                        std::fs::Permissions::from_mode(sanitized),
                    );
                }
            }
        }
    }

    Ok(())
}

fn is_path_safe(path: &Path) -> bool {
    if path.is_absolute() {
        return false;
    }
    for comp in path.components() {
        if matches!(comp, Component::ParentDir) {
            return false;
        }
    }
    true
}

fn unpack_tar_safely<R: Read>(mut archive: tar::Archive<R>, dest_dir: &Path) -> Result<()> {
    for entry in archive
        .entries()
        .map_err(|e| WrightError::context("failed to read archive entries", e))?
    {
        let mut entry = entry.map_err(|e| WrightError::context("failed to read tar entry", e))?;

        let path = entry
            .path()
            .map_err(|e| WrightError::context("failed to read entry path", e))?;

        if !is_path_safe(&path) {
            return Err(WrightError::PartError(format!(
                "unsafe path in archive: {}",
                path.to_string_lossy()
            )));
        }

        // The tar crate's unpack_in strips setuid/setgid/sticky bits (a security
        // measure). Capture the full mode and entry type from the header beforehand
        // so we can re-apply canonicalized permissions afterwards, ensuring directories
        // are world-traversable (0755) and files are properly accessible even under strict umask.
        #[cfg(unix)]
        let restore = {
            let mode = entry.header().mode().ok();
            let entry_type = entry.header().entry_type();
            let is_file = matches!(
                entry_type,
                tar::EntryType::Regular | tar::EntryType::GNUSparse
            );
            let is_dir = entry_type == tar::EntryType::Directory;
            let dest = dest_dir.join(&*path);
            (mode, is_file, is_dir, dest)
        };

        entry
            .unpack_in(dest_dir)
            .map_err(|e| WrightError::context("tar extract failed", e))?;

        #[cfg(unix)]
        {
            let (mode, is_file, is_dir, dest) = restore;
            if let Some(m) = mode {
                if is_file {
                    let sanitized = canonicalize_file_mode(m);
                    let _ =
                        std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(sanitized));
                } else if is_dir {
                    let sanitized = canonicalize_dir_mode(m);
                    let _ =
                        std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(sanitized));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn create_tar_zst_with_path(path: &str) -> tempfile::NamedTempFile {
        let tmp = tempfile::NamedTempFile::new().unwrap();
        let file = std::fs::File::create(tmp.path()).unwrap();
        let mut encoder = zstd::Encoder::new(file, 3).unwrap();
        let tar = build_raw_tar(path, b"evil");
        encoder.write_all(&tar).unwrap();
        encoder.finish().unwrap();
        tmp
    }

    fn create_tar_gz_with_path(path: &str) -> tempfile::NamedTempFile {
        let tmp = tempfile::NamedTempFile::new().unwrap();
        let file = std::fs::File::create(tmp.path()).unwrap();
        let mut encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let tar = build_raw_tar(path, b"evil");
        encoder.write_all(&tar).unwrap();
        encoder.finish().unwrap();
        tmp
    }

    fn create_tar_xz_with_path(path: &str) -> tempfile::NamedTempFile {
        let tmp = tempfile::NamedTempFile::new().unwrap();
        let file = std::fs::File::create(tmp.path()).unwrap();
        let mut encoder = xz2::write::XzEncoder::new(file, 6);
        let tar = build_raw_tar(path, b"evil");
        encoder.write_all(&tar).unwrap();
        encoder.finish().unwrap();
        tmp
    }

    fn create_tar_bz2_with_path(path: &str) -> tempfile::NamedTempFile {
        let tmp = tempfile::NamedTempFile::new().unwrap();
        let file = std::fs::File::create(tmp.path()).unwrap();
        let mut encoder = bzip2::write::BzEncoder::new(file, bzip2::Compression::default());
        let tar = build_raw_tar(path, b"evil");
        encoder.write_all(&tar).unwrap();
        encoder.finish().unwrap();
        tmp
    }

    fn build_raw_tar(path: &str, data: &[u8]) -> Vec<u8> {
        fn write_octal(dst: &mut [u8], value: u64) {
            let s = format!("{:o}", value);
            let start = dst.len().saturating_sub(s.len() + 1);
            for b in dst.iter_mut() {
                *b = b'0';
            }
            dst[dst.len() - 1] = 0;
            dst[start..start + s.len()].copy_from_slice(s.as_bytes());
        }

        let mut header = [0u8; 512];
        let name_bytes = path.as_bytes();
        let name_len = name_bytes.len().min(100);
        header[0..name_len].copy_from_slice(&name_bytes[..name_len]);
        write_octal(&mut header[100..108], 0o644);
        write_octal(&mut header[108..116], 0);
        write_octal(&mut header[116..124], 0);
        write_octal(&mut header[124..136], data.len() as u64);
        write_octal(&mut header[136..148], 0);
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");

        for b in header[148..156].iter_mut() {
            *b = b' ';
        }
        let checksum: u32 = header.iter().map(|b| *b as u32).sum();
        let checksum_str = format!("{:06o}\0 ", checksum);
        header[148..156].copy_from_slice(checksum_str.as_bytes());

        let mut out = Vec::new();
        out.extend_from_slice(&header);
        out.extend_from_slice(data);
        let pad = (512 - (data.len() % 512)) % 512;
        out.extend(std::iter::repeat_n(0u8, pad));
        out.extend_from_slice(&[0u8; 1024]);
        out
    }

    #[test]
    fn test_extract_rejects_parent_dir_paths() {
        let archive = create_tar_zst_with_path("../evil.txt");
        let dest = tempfile::tempdir().unwrap();

        let result = extract_tar_zst(archive.path(), dest.path());
        assert!(result.is_err());
    }

    #[test]
    fn test_extract_rejects_absolute_paths() {
        let archive = create_tar_zst_with_path("/evil.txt");
        let dest = tempfile::tempdir().unwrap();

        let result = extract_tar_zst(archive.path(), dest.path());
        assert!(result.is_err());
    }

    #[test]
    fn test_extract_gz_rejects_parent_dir_paths() {
        let archive = create_tar_gz_with_path("../evil.txt");
        let dest = tempfile::tempdir().unwrap();

        let result = extract_tar_gz(archive.path(), dest.path());
        assert!(result.is_err());
    }

    #[test]
    fn test_extract_xz_rejects_parent_dir_paths() {
        let archive = create_tar_xz_with_path("../evil.txt");
        let dest = tempfile::tempdir().unwrap();

        let result = extract_tar_xz(archive.path(), dest.path());
        assert!(result.is_err());
    }

    #[test]
    fn test_extract_bz2_rejects_parent_dir_paths() {
        let archive = create_tar_bz2_with_path("../evil.txt");
        let dest = tempfile::tempdir().unwrap();

        let result = extract_tar_bz2(archive.path(), dest.path());
        assert!(result.is_err());
    }

    fn create_tar_lz_with_path(path: &str) -> tempfile::NamedTempFile {
        use lzma_rust::LzipWriter;
        let tmp = tempfile::NamedTempFile::new().unwrap();
        let file = std::fs::File::create(tmp.path()).unwrap();
        let mut encoder = LzipWriter::new(file, Default::default());
        let tar = build_raw_tar(path, b"evil");
        encoder.write_all(&tar).unwrap();
        encoder.finish().unwrap();
        tmp
    }

    #[test]
    fn test_extract_lz_rejects_parent_dir_paths() {
        let archive = create_tar_lz_with_path("../evil.txt");
        let dest = tempfile::tempdir().unwrap();

        let result = extract_tar_lz(archive.path(), dest.path());
        assert!(result.is_err());
    }

    #[test]
    fn test_extract_zip_writes_files_and_skips_unsafe_entries() {
        use zip::write::SimpleFileOptions;

        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("archive.zip");
        {
            let file = std::fs::File::create(&archive_path).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            writer
                .add_directory("usr/", SimpleFileOptions::default())
                .unwrap();
            writer
                .start_file(
                    "usr/bin/tool",
                    SimpleFileOptions::default()
                        .compression_method(zip::CompressionMethod::Deflated),
                )
                .unwrap();
            writer.write_all(b"#!/bin/sh\n").unwrap();
            writer
                .start_file("../escaped.txt", SimpleFileOptions::default())
                .unwrap();
            writer.write_all(b"must not escape").unwrap();
            writer.finish().unwrap();
        }

        let dest = dir.path().join("out");
        std::fs::create_dir_all(&dest).unwrap();
        extract_zip(&archive_path, &dest).unwrap();

        assert_eq!(
            std::fs::read_to_string(dest.join("usr/bin/tool")).unwrap(),
            "#!/bin/sh\n"
        );
        assert!(!dir.path().join("escaped.txt").exists());
        assert!(!dest.join("../escaped.txt").exists());
    }
}
