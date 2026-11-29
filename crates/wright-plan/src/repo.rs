//! Plan repository descriptors (`repo.toml`) and the `sharded-v1` layout
//! (ADR-0066).
//!
//! Every plan root (`plans_dir` or an `extra_plans_dirs` entry) may carry a
//! `repo.toml` at its top level naming the repository, selecting its physical
//! layout, and declaring a tier dependency policy. A root without one is an
//! unnamed `scan` root with no tier policy.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

use crate::error::{Result, WrightError};

/// File name of the optional repository descriptor at a plan root.
pub const REPO_FILE: &str = "repo.toml";

/// File name of a plan manifest.
pub const PLAN_FILE: &str = "plan.toml";

/// Directory under a `sharded-v1` root that holds the shard tree.
pub const SHARDED_PLANS_DIR: &str = "plans";

/// Directory under every plan root that holds its folios (`<name>.toml`).
pub const FOLIOS_DIR: &str = "folios";

/// Folio search directories for ordered plan roots: `<root>/folios` each,
/// in the same precedence order (ADR-0067).
pub fn folio_dirs(roots: &[PathBuf]) -> Vec<PathBuf> {
    roots.iter().map(|root| root.join(FOLIOS_DIR)).collect()
}

static REPO_NAME_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"^[a-z0-9][a-z0-9._-]*$").unwrap());

static TOKEN_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"^[a-z0-9][a-z0-9_-]*$").unwrap());

/// Whether `token` is a valid tier or tag identifier (`^[a-z0-9][a-z0-9_-]*$`).
pub fn is_valid_token(token: &str) -> bool {
    TOKEN_RE.is_match(token)
}

/// Physical arrangement of plans under a root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RepoLayout {
    /// Plans may live anywhere under the root; the root is walked once.
    #[default]
    Scan,
    /// Plans live at `<root>/plans/<shard_for(name)>/<name>/plan.toml` and are
    /// located by a single `stat`, without walking the tree.
    ShardedV1,
}

impl std::fmt::Display for RepoLayout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            RepoLayout::Scan => "scan",
            RepoLayout::ShardedV1 => "sharded-v1",
        })
    }
}

/// Parsed and self-validated `repo.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RepoConfig {
    pub name: String,
    #[serde(default)]
    pub layout: RepoLayout,
    /// Tier → tiers its plans may depend on.
    #[serde(default)]
    pub tiers: BTreeMap<String, Vec<String>>,
}

impl RepoConfig {
    /// Parse and validate `repo.toml` content.
    pub fn parse(content: &str) -> Result<Self> {
        let config: Self = toml::from_str(content)
            .map_err(|e| WrightError::ValidationError(format!("invalid {REPO_FILE}: {e}")))?;
        config.validate()?;
        Ok(config)
    }

    /// Load `<root>/repo.toml`, or `None` when the root has no descriptor.
    pub fn load(root: &Path) -> Result<Option<Self>> {
        let path = root.join(REPO_FILE);
        let content = match std::fs::read_to_string(&path) {
            Ok(content) => content,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                return Err(WrightError::context(
                    format!("failed to read {}", path.display()),
                    e,
                ));
            }
        };
        Self::parse(&content)
            .map(Some)
            .map_err(|e| WrightError::ValidationError(format!("{}: {e}", path.display())))
    }

    fn validate(&self) -> Result<()> {
        if !REPO_NAME_RE.is_match(&self.name) {
            return Err(WrightError::ValidationError(format!(
                "invalid repository name '{}': must match [a-z0-9][a-z0-9._-]*",
                self.name
            )));
        }
        for (tier, allowed) in &self.tiers {
            if !is_valid_token(tier) {
                return Err(WrightError::ValidationError(format!(
                    "invalid tier name '{tier}': must match [a-z0-9][a-z0-9_-]*"
                )));
            }
            let mut seen = BTreeSet::new();
            for dep_tier in allowed {
                if !self.tiers.contains_key(dep_tier) {
                    return Err(WrightError::ValidationError(format!(
                        "tier '{tier}' allows undefined tier '{dep_tier}'"
                    )));
                }
                if !seen.insert(dep_tier) {
                    return Err(WrightError::ValidationError(format!(
                        "tier '{tier}' lists '{dep_tier}' more than once"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Render as `repo.toml` content that [`Self::parse`] reads back.
    pub fn to_toml(&self) -> String {
        toml::to_string(self).expect("repo descriptor is always serializable")
    }

    /// Whether a plan in `tier` may depend on a plan in `dep_tier`.
    /// `None` when `tier` is not defined by this repository.
    pub fn allows(&self, tier: &str, dep_tier: &str) -> Option<bool> {
        self.tiers
            .get(tier)
            .map(|allowed| allowed.iter().any(|t| t == dep_tier))
    }
}

/// One configured plan root together with its descriptor.
#[derive(Debug, Clone)]
pub struct PlanRoot {
    pub dir: PathBuf,
    /// `None` when the root has no `repo.toml`.
    pub repo: Option<RepoConfig>,
}

impl PlanRoot {
    /// Open a root, loading its `repo.toml` when present.
    pub fn open(dir: PathBuf) -> Result<Self> {
        let repo = RepoConfig::load(&dir)?;
        Ok(Self { dir, repo })
    }

    pub fn layout(&self) -> RepoLayout {
        self.repo.as_ref().map(|r| r.layout).unwrap_or_default()
    }

    pub fn name(&self) -> Option<&str> {
        self.repo.as_ref().map(|r| r.name.as_str())
    }

    /// The tier policy, when the repository declares a non-empty `[tiers]`.
    pub fn tier_policy(&self) -> Option<&RepoConfig> {
        self.repo.as_ref().filter(|r| !r.tiers.is_empty())
    }

    /// `<root>/folios`.
    pub fn folios_dir(&self) -> PathBuf {
        self.dir.join(FOLIOS_DIR)
    }

    /// Canonical `plan.toml` location of `name` in a `sharded-v1` root.
    pub fn sharded_path(&self, name: &str) -> PathBuf {
        sharded_plan_path(&self.dir, name)
    }

    /// Human-readable label: the repository name, else the directory.
    pub fn label(&self) -> String {
        match self.name() {
            Some(name) => format!("{name} ({})", self.dir.display()),
            None => self.dir.display().to_string(),
        }
    }
}

/// Shard directory for a plan name: its first two bytes, or the whole name
/// when it is shorter. Plan names are ASCII, so this never splits a character;
/// a non-ASCII input falls back to the whole name rather than panicking.
pub fn shard_for(name: &str) -> &str {
    name.get(..2).unwrap_or(name)
}

/// `<root>/plans/<shard_for(name)>/<name>/plan.toml`.
pub fn sharded_plan_path(root: &Path, name: &str) -> PathBuf {
    root.join(SHARDED_PLANS_DIR)
        .join(shard_for(name))
        .join(name)
        .join(PLAN_FILE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shard_for_handles_short_and_long_names() {
        assert_eq!(shard_for("r"), "r");
        assert_eq!(shard_for("go"), "go");
        assert_eq!(shard_for("procps-ng"), "pr");
        assert_eq!(shard_for("é"), "é");
    }

    #[test]
    fn sharded_paths_follow_the_contract() {
        let root = Path::new("/repo");
        assert_eq!(
            sharded_plan_path(root, "procps-ng"),
            Path::new("/repo/plans/pr/procps-ng/plan.toml")
        );
        assert_eq!(
            sharded_plan_path(root, "go"),
            Path::new("/repo/plans/go/go/plan.toml")
        );
        assert_eq!(
            sharded_plan_path(root, "r"),
            Path::new("/repo/plans/r/r/plan.toml")
        );
    }

    #[test]
    fn parses_sharded_repo_with_tiers() {
        let config = RepoConfig::parse(
            r#"
name = "official"
layout = "sharded-v1"

[tiers]
core    = ["core"]
extra   = ["core", "extra"]
testing = ["core", "extra", "testing"]
"#,
        )
        .unwrap();
        assert_eq!(config.name, "official");
        assert_eq!(config.layout, RepoLayout::ShardedV1);
        assert_eq!(config.allows("extra", "core"), Some(true));
        assert_eq!(config.allows("core", "testing"), Some(false));
        assert_eq!(config.allows("nope", "core"), None);
    }

    #[test]
    fn descriptor_round_trips() {
        let config = RepoConfig::parse(
            "name = \"official\"\nlayout = \"sharded-v1\"\n[tiers]\ncore = [\"core\"]\nextra = [\"core\", \"extra\"]\n",
        )
        .unwrap();
        assert_eq!(RepoConfig::parse(&config.to_toml()).unwrap(), config);
    }

    #[test]
    fn layout_defaults_to_scan() {
        let config = RepoConfig::parse("name = \"local\"").unwrap();
        assert_eq!(config.layout, RepoLayout::Scan);
        assert!(config.tiers.is_empty());
    }

    #[test]
    fn rejects_undefined_tier_reference() {
        let err = RepoConfig::parse("name = \"x\"\n[tiers]\ncore = [\"nonexistent\"]\n")
            .unwrap_err()
            .to_string();
        assert!(err.contains("undefined tier 'nonexistent'"), "{err}");
    }

    #[test]
    fn rejects_malformed_descriptors() {
        for bad in [
            "",
            "name = \"\"",
            "name = \"Official\"",
            "name = \"x\"\nlayout = \"flat\"",
            "name = \"x\"\nunknown = 1",
            "name = \"x\"\n[tiers]\nCore = []",
            "name = \"x\"\n[tiers]\ncore = [\"core\", \"core\"]",
        ] {
            assert!(RepoConfig::parse(bad).is_err(), "accepted: {bad:?}");
        }
    }

    #[test]
    fn missing_descriptor_is_unnamed_scan_root() {
        let temp = tempfile::tempdir().unwrap();
        let root = PlanRoot::open(temp.path().to_path_buf()).unwrap();
        assert!(root.repo.is_none());
        assert_eq!(root.layout(), RepoLayout::Scan);
        assert!(root.tier_policy().is_none());
    }

    #[test]
    fn invalid_descriptor_names_its_path() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join(REPO_FILE), "layout = \"scan\"").unwrap();
        let err = PlanRoot::open(temp.path().to_path_buf())
            .unwrap_err()
            .to_string();
        assert!(err.contains(REPO_FILE), "{err}");
    }
}
