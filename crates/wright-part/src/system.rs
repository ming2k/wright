//! System-level manifest written by `wright launch`.
//!
//! A part archive records one delivery. A launched root needs a record of the
//! *system* that launch produced: the resolved plan set, the provided
//! externals, the boot contract, and the provenance already stored in the
//! target registry. `wright image` consumes this manifest, so an image can
//! state exactly what it contains without trusting the staging directory's
//! mutable state.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Result, WrightError};
use crate::folio::{BootManifest, FolioProvide};

/// Current on-disk format version. A reader must reject versions it does not
/// understand rather than silently misinterpreting a newer system.
pub const SYSTEM_MANIFEST_FORMAT: u32 = 1;

/// Location of the manifest inside a launched root.
pub const SYSTEM_MANIFEST_PATH: &str = "var/lib/wright/system.toml";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemManifest {
    pub format: u32,
    pub name: String,
    pub version: String,
    pub arch: String,
    pub wright_version: String,
    pub built_at: String,
    #[serde(default)]
    pub plans: Vec<SystemPlan>,
    #[serde(default)]
    pub provides: Vec<FolioProvide>,
    #[serde(default)]
    pub boot: Option<BootManifest>,
}

/// One deployed plan as recorded by the target registry.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemPlan {
    pub name: String,
    pub version: String,
    pub release: i64,
    pub epoch: i64,
    pub arch: String,
    #[serde(default)]
    pub plan_checksum: Option<String>,
    #[serde(default)]
    pub source_checksums: Vec<String>,
}

impl SystemManifest {
    /// The target's effective boot contract. `etc/wright/boot.toml` is the
    /// fast path; the system manifest is the durable fallback if that file was
    /// removed or the target predates the split.
    pub fn boot_contract(root: &Path) -> Result<Option<BootManifest>> {
        if let Some(boot) = BootManifest::load_from_target(root)? {
            return Ok(Some(boot));
        }
        Ok(Self::load(root)?.and_then(|manifest| manifest.boot))
    }

    pub fn path(root: &Path) -> PathBuf {
        root.join(SYSTEM_MANIFEST_PATH)
    }

    /// Load a manifest written by launch. A missing manifest is not an error;
    /// it means the directory is not a launched Wright system.
    pub fn load(root: &Path) -> Result<Option<Self>> {
        let path = Self::path(root);
        if !path.is_file() {
            return Ok(None);
        }
        let raw = std::fs::read_to_string(&path).map_err(|e| {
            WrightError::context(
                format!("failed to read system manifest {}", path.display()),
                e,
            )
        })?;
        let manifest: Self = toml::from_str(&raw).map_err(|e| {
            WrightError::context(format!("invalid system manifest {}", path.display()), e)
        })?;
        if manifest.format != SYSTEM_MANIFEST_FORMAT {
            return Err(WrightError::PartError(format!(
                "system manifest {} uses format {}, but this wright understands {}",
                path.display(),
                manifest.format,
                SYSTEM_MANIFEST_FORMAT
            )));
        }
        Ok(Some(manifest))
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        let path = Self::path(root);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                WrightError::context(
                    format!(
                        "failed to create system manifest directory {}",
                        parent.display()
                    ),
                    e,
                )
            })?;
        }
        let content = toml::to_string_pretty(self)
            .map_err(|e| WrightError::context("serialize system manifest", e))?;
        std::fs::write(&path, content).map_err(|e| {
            WrightError::context(
                format!("failed to write system manifest {}", path.display()),
                e,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_a_system_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        let manifest = SystemManifest {
            format: SYSTEM_MANIFEST_FORMAT,
            name: "rescue".into(),
            version: "1".into(),
            arch: "x86_64".into(),
            wright_version: "5.8.7".into(),
            built_at: "2026-01-01T00:00:00Z".into(),
            plans: vec![SystemPlan {
                name: "base".into(),
                version: "1.0".into(),
                release: 1,
                epoch: 0,
                arch: "x86_64".into(),
                plan_checksum: Some("abc".into()),
                source_checksums: vec!["def".into()],
            }],
            provides: vec![FolioProvide {
                name: "linux".into(),
                version: "6.12".into(),
            }],
            boot: Some(BootManifest {
                kernel: Some("/boot/vmlinuz".into()),
                ..Default::default()
            }),
        };
        manifest.save(tmp.path()).unwrap();
        let loaded = SystemManifest::load(tmp.path()).unwrap().unwrap();
        assert_eq!(loaded.name, "rescue");
        assert_eq!(loaded.plans[0].name, "base");
        assert_eq!(
            loaded.boot.unwrap().kernel.as_deref(),
            Some("/boot/vmlinuz")
        );
    }

    #[test]
    fn rejects_an_unknown_format() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("var/lib/wright")).unwrap();
        std::fs::write(
            tmp.path().join(SYSTEM_MANIFEST_PATH),
            r#"format = 999
name = "future"
version = "1"
arch = "x86_64"
wright_version = "9"
built_at = "now"
"#,
        )
        .unwrap();
        let error = SystemManifest::load(tmp.path()).unwrap_err().to_string();
        assert!(error.contains("format 999"), "{error}");
    }
}
