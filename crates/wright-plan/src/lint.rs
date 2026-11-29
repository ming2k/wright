//! Static diagnostics for plan style, repository structure, and tier
//! policy.

use crate::discovery::{PlanEntry, PlanIndex, RepoIssue};
use crate::error::Result;
use crate::manifest::{PlanManifest, Source};
use crate::repo::RepoLayout;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LintLevel {
    /// Fails `wright lint`.
    Error,
    Warning,
    Help,
}

impl std::fmt::Display for LintLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LintLevel::Error => write!(f, "error"),
            LintLevel::Warning => write!(f, "warning"),
            LintLevel::Help => write!(f, "help"),
        }
    }
}

/// A single diagnostic reported by static analysis of a plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LintDiagnostic {
    pub code: &'static str,
    pub level: LintLevel,
    pub message: String,
    pub help: Option<String>,
}

/// Analyze a parsed plan and return actionable diagnostics.
pub fn lint_manifest(manifest: &PlanManifest) -> Vec<LintDiagnostic> {
    let mut diagnostics = Vec::new();

    lint_version_variables(manifest, &mut diagnostics);
    lint_hardcoded_system_paths(manifest, &mut diagnostics);
    lint_extract_to_paths(manifest, &mut diagnostics);
    lint_metadata_quality(manifest, &mut diagnostics);

    diagnostics
}

/// Analyze an indexed plan: [`lint_manifest`] plus its placement in its root
/// and its tier boundaries.
pub fn lint_plan(
    index: &PlanIndex,
    entry: &PlanEntry,
    manifest: &PlanManifest,
) -> Result<Vec<LintDiagnostic>> {
    let mut diagnostics = lint_manifest(manifest);
    lint_directory_name(index, entry, &mut diagnostics);
    lint_tier_policy(index, entry, manifest, &mut diagnostics)?;
    Ok(diagnostics)
}

/// Repository-wide structure: misplaced sharded files (L006), cross-root
/// shadowing of plans and folios (L008), plan files whose name cannot be
/// read (L009), and stray entries in `folios/` (L010).
pub fn lint_repository(index: &PlanIndex) -> Result<Vec<LintDiagnostic>> {
    let catalog = index.catalog()?;
    let mut diagnostics = Vec::new();

    for issue in catalog.issues() {
        diagnostics.push(match issue {
            RepoIssue::Misplaced {
                root,
                path,
                name,
                expected,
            } => LintDiagnostic {
                code: "L006",
                level: LintLevel::Error,
                message: format!(
                    "plan '{name}' at {} is outside its sharded-v1 location in {}; \
                     it cannot be resolved by name",
                    path.display(),
                    index.root(*root).label()
                ),
                help: Some(format!("move it to {}", expected.display())),
            },
            RepoIssue::Unreadable { path, reason, .. } => LintDiagnostic {
                code: "L009",
                level: LintLevel::Error,
                message: format!("unreadable plan file {}: {reason}", path.display()),
                help: Some("fix the file or remove it from the plan root".to_string()),
            },
            RepoIssue::StrayFolio { path, .. } => LintDiagnostic {
                code: "L010",
                level: LintLevel::Error,
                message: format!("{} is not a folio", path.display()),
                help: Some(
                    "folios/ holds only <name>.toml folio files with a valid plan-style name"
                        .to_string(),
                ),
            },
        });
    }

    for (name, hidden) in catalog.shadowed_folios() {
        let Some(active) = catalog.folio(name) else {
            continue;
        };
        diagnostics.push(LintDiagnostic {
            code: "L008",
            level: LintLevel::Warning,
            message: format!(
                "folio '@{name}' at {} shadows {}",
                active.path.display(),
                hidden
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            help: Some(
                "the earliest root in plans_dir/extra_plans_dirs wins; remove or rename the \
                 duplicate if the override is unintended"
                    .to_string(),
            ),
        });
    }

    for (name, hidden) in catalog.shadowed() {
        let Some(active) = catalog.get(name) else {
            continue;
        };
        diagnostics.push(LintDiagnostic {
            code: "L008",
            level: LintLevel::Warning,
            message: format!(
                "plan '{name}' at {} shadows {}",
                active.path.display(),
                hidden
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            help: Some(
                "the earliest root in plans_dir/extra_plans_dirs wins; remove or rename the \
                 duplicate if the override is unintended"
                    .to_string(),
            ),
        });
    }

    Ok(diagnostics)
}

/// L005: a plan's directory must be named after the plan. Advisory in
/// `scan` roots, an error in `sharded-v1` roots.
fn lint_directory_name(
    index: &PlanIndex,
    entry: &PlanEntry,
    diagnostics: &mut Vec<LintDiagnostic>,
) {
    let dir_name = entry
        .path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str());
    if dir_name == Some(entry.name.as_str()) {
        return;
    }
    let level = match index.root(entry.root).layout() {
        RepoLayout::Scan => LintLevel::Warning,
        RepoLayout::ShardedV1 => LintLevel::Error,
    };
    diagnostics.push(LintDiagnostic {
        code: "L005",
        level,
        message: format!(
            "plan '{}' lives in directory '{}', not '{}'",
            entry.name,
            dir_name.unwrap_or(""),
            entry.name
        ),
        help: Some(format!("rename the directory to '{}'", entry.name)),
    });
}

static EMPTY: Vec<String> = Vec::new();

/// L007: tier policy of the plan's repository (`[tiers]` in `repo.toml`).
fn lint_tier_policy(
    index: &PlanIndex,
    entry: &PlanEntry,
    manifest: &PlanManifest,
    diagnostics: &mut Vec<LintDiagnostic>,
) -> Result<()> {
    let root = index.root(entry.root);
    let Some(policy) = root.tier_policy() else {
        return Ok(());
    };
    let defined = || policy.tiers.keys().cloned().collect::<Vec<_>>().join(", ");

    let Some(tier) = manifest.metadata.tier.as_deref() else {
        diagnostics.push(LintDiagnostic {
            code: "L007",
            level: LintLevel::Warning,
            message: format!(
                "plan '{}' declares no tier, but {} defines a tier policy",
                entry.name,
                root.label()
            ),
            help: Some(format!("add `tier = \"...\"` (one of: {})", defined())),
        });
        return Ok(());
    };
    if !policy.tiers.contains_key(tier) {
        diagnostics.push(LintDiagnostic {
            code: "L007",
            level: LintLevel::Error,
            message: format!(
                "plan '{}' declares tier '{tier}', which {} does not define",
                entry.name,
                root.label()
            ),
            help: Some(format!("use one of: {}", defined())),
        });
        return Ok(());
    }

    // `mvp.toml` overrides are bootstrap edges and bound by the same policy.
    let mvp = manifest.mvp.as_ref();
    let dep_fields = [
        ("build_deps", &manifest.build_deps),
        ("link_deps", &manifest.link_deps),
        ("runtime_deps", &manifest.runtime_deps),
        ("mvp build_deps", mvp.map_or(&EMPTY, |m| &m.build_deps)),
        ("mvp link_deps", mvp.map_or(&EMPTY, |m| &m.link_deps)),
        ("mvp runtime_deps", mvp.map_or(&EMPTY, |m| &m.runtime_deps)),
    ];
    let mut seen = std::collections::HashSet::new();
    for (field, deps) in dep_fields {
        for dep_raw in deps {
            let dep_name = wright_model::version::parse_dependency(dep_raw)
                .map(|(name, _)| name)
                .unwrap_or_else(|_| dep_raw.clone());
            let dep_ref = wright_model::version::parse_dep_ref(&dep_name);
            let Some(dep_entry) = index.resolve_dependency(&dep_ref)? else {
                continue;
            };
            let dep_plan = dep_entry.name.as_str();
            if dep_plan == entry.name || !seen.insert((field, dep_plan.to_string())) {
                continue;
            }
            if index.root(dep_entry.root).tier_policy().is_none() {
                continue;
            }
            // Unparseable dependencies are reported when they are linted.
            let Ok(Some(dep_manifest)) = index.manifest_for(dep_plan) else {
                continue;
            };
            let Some(dep_tier) = dep_manifest.metadata.tier.as_deref() else {
                continue;
            };
            if policy.allows(tier, dep_tier) == Some(false) {
                diagnostics.push(LintDiagnostic {
                    code: "L007",
                    level: LintLevel::Error,
                    message: format!(
                        "plan '{}' (tier '{tier}') {field} on '{dep_plan}' (tier '{dep_tier}') \
                         crosses the tier boundary",
                        entry.name
                    ),
                    help: Some(format!(
                        "tier '{tier}' may depend on: {}",
                        policy.tiers[tier].join(", ")
                    )),
                });
            }
        }
    }
    Ok(())
}

/// L001: Check for hardcoded version strings in source locators.
fn lint_version_variables(manifest: &PlanManifest, diagnostics: &mut Vec<LintDiagnostic>) {
    let Some(ref version) = manifest.metadata.version else {
        return;
    };
    let ver_str = version.trim();
    if ver_str.len() < 2 {
        return;
    }

    for (idx, source) in manifest.sources.entries.iter().enumerate() {
        let (kind, url_or_path) = match source {
            Source::Http(s) => ("source URL", s.url.as_str()),
            Source::Git(s) => ("git URL", s.url.as_str()),
            Source::Local(s) => ("local source path", s.path.as_str()),
        };

        if url_or_path.contains(ver_str) && !url_or_path.contains("${VERSION}") {
            diagnostics.push(LintDiagnostic {
                code: "L001",
                level: LintLevel::Warning,
                message: format!(
                    "hardcoded version '{}' found in {} #{}",
                    ver_str,
                    kind,
                    idx + 1
                ),
                help: Some(format!(
                    "use '${{VERSION}}' instead of hardcoding '{}' in {}",
                    ver_str, kind
                )),
            });
        }
    }
}

/// L002: Check for hardcoded system paths (/usr/local) in pipeline scripts.
fn lint_hardcoded_system_paths(manifest: &PlanManifest, diagnostics: &mut Vec<LintDiagnostic>) {
    for (stage_name, stage) in &manifest.pipeline {
        if stage.script.contains("/usr/local") {
            diagnostics.push(LintDiagnostic {
                code: "L002",
                level: LintLevel::Warning,
                message: format!(
                    "hardcoded path '/usr/local' found in pipeline stage '{}'",
                    stage_name
                ),
                help: Some(
                    "install under '${STAGING_DIR}/usr' instead of '/usr/local'".to_string(),
                ),
            });
        }
    }
}

/// L003: Check for absolute paths in `extract_to`.
fn lint_extract_to_paths(manifest: &PlanManifest, diagnostics: &mut Vec<LintDiagnostic>) {
    for (idx, source) in manifest.sources.entries.iter().enumerate() {
        let extract_to = match source {
            Source::Http(s) => s.extract_to.as_deref(),
            Source::Git(s) => s.extract_to.as_deref(),
            Source::Local(s) => s.extract_to.as_deref(),
        };

        if let Some(path) = extract_to
            && path.starts_with('/')
        {
            diagnostics.push(LintDiagnostic {
                code: "L003",
                level: LintLevel::Warning,
                message: format!(
                    "absolute path '{}' in 'extract_to' for source #{}: may escape build sandbox",
                    path,
                    idx + 1
                ),
                help: Some("use a path relative to '${WORKDIR}' for 'extract_to'".to_string()),
            });
        }
    }
}

/// L004: Check for placeholder text in metadata (description/license).
fn lint_metadata_quality(manifest: &PlanManifest, diagnostics: &mut Vec<LintDiagnostic>) {
    let desc = manifest.metadata.description.trim().to_lowercase();
    if desc == "todo" || desc == "fixme" || desc == "none" || desc.len() < 5 {
        diagnostics.push(LintDiagnostic {
            code: "L004",
            level: LintLevel::Warning,
            message: format!(
                "placeholder or overly brief description '{}'",
                manifest.metadata.description
            ),
            help: Some("provide a clear, detailed summary of what this part does".to_string()),
        });
    }

    let license = manifest.metadata.license.trim().to_lowercase();
    if license == "todo" || license == "fixme" || license == "unknown" {
        diagnostics.push(LintDiagnostic {
            code: "L004",
            level: LintLevel::Warning,
            message: format!(
                "placeholder license identifier '{}'",
                manifest.metadata.license
            ),
            help: Some(
                "use a standard SPDX license identifier (e.g. 'MIT', 'GPL-3.0-only')".to_string(),
            ),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo::{REPO_FILE, sharded_plan_path};
    use std::path::{Path, PathBuf};

    fn write(path: &Path, content: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn plan_toml(name: &str, extra: &str) -> String {
        format!(
            "name = \"{name}\"\nversion = \"1.0.0\"\nrelease = 1\ndescription = \"demo plan\"\nlicense = \"MIT\"\narch = \"x86_64\"\n{extra}"
        )
    }

    fn lint_named(index: &PlanIndex, name: &str) -> Vec<LintDiagnostic> {
        let entry = index.entry_for(name).unwrap().unwrap();
        let manifest = index.manifest_for(name).unwrap().unwrap();
        lint_plan(index, &entry, &manifest).unwrap()
    }

    fn has(diags: &[LintDiagnostic], code: &str, level: LintLevel, needle: &str) -> bool {
        diags
            .iter()
            .any(|d| d.code == code && d.level == level && d.message.contains(needle))
    }

    fn tiered_repo(dir: &Path) {
        write(
            &dir.join(REPO_FILE),
            "name = \"official\"\nlayout = \"sharded-v1\"\n\n[tiers]\ncore = [\"core\"]\nextra = [\"core\", \"extra\"]\ntesting = [\"core\", \"extra\", \"testing\"]\n",
        );
    }

    fn add_sharded(dir: &Path, name: &str, extra: &str) -> PathBuf {
        let path = sharded_plan_path(dir, name);
        write(&path, &plan_toml(name, extra));
        path
    }

    #[test]
    fn flags_mismatched_directory_name_in_scan_root() {
        let temp = tempfile::tempdir().unwrap();
        write(&temp.path().join("wrong/plan.toml"), &plan_toml("demo", ""));
        let index = PlanIndex::discover(&[temp.path().to_path_buf()]).unwrap();
        let diags = lint_named(&index, "demo");
        assert!(
            has(&diags, "L005", LintLevel::Warning, "'wrong'"),
            "{diags:?}"
        );
    }

    #[test]
    fn flags_misplaced_sharded_file() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        tiered_repo(&root);
        write(
            &root.join("plans/net/curl/plan.toml"),
            &plan_toml("curl", ""),
        );
        let index = PlanIndex::discover(std::slice::from_ref(&root)).unwrap();
        let diags = lint_repository(&index).unwrap();
        assert!(has(&diags, "L006", LintLevel::Error, "'curl'"), "{diags:?}");
        assert!(
            diags[0]
                .help
                .as_deref()
                .unwrap()
                .contains("plans/cu/curl/plan.toml")
        );
    }

    #[test]
    fn enforces_tier_policy() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        tiered_repo(&root);
        add_sharded(&root, "exp", "tier = \"testing\"\n");
        add_sharded(&root, "base", "tier = \"core\"\n");
        add_sharded(
            &root,
            "glibc",
            "tier = \"core\"\nbuild_deps = [\"exp >= 1.0\", \"base\"]\n",
        );
        add_sharded(
            &root,
            "app",
            "tier = \"extra\"\nruntime_deps = [\"base\"]\n",
        );
        add_sharded(&root, "odd", "tier = \"unstable\"\n");
        add_sharded(
            &root,
            "exp-multi",
            "tier = \"testing\"\n[[output]]\nname = \"exp-multi\"\n\n[[output]]\nname = \"libexp\"\ndescription = \"lib\"\ninclude = [\"/usr/lib/**\"]\n",
        );
        // A bare output name resolves to its owning plan (ADR-0063).
        add_sharded(
            &root,
            "sneaky",
            "tier = \"core\"\nlink_deps = [\"libexp\"]\n",
        );
        let boot = add_sharded(&root, "boot", "tier = \"core\"\n");
        write(&boot.with_file_name("mvp.toml"), "build_deps = [\"exp\"]\n");
        add_sharded(&root, "untiered", "");
        let index = PlanIndex::discover(std::slice::from_ref(&root)).unwrap();

        let glibc = lint_named(&index, "glibc");
        assert!(
            has(&glibc, "L007", LintLevel::Error, "'exp' (tier 'testing')"),
            "{glibc:?}"
        );
        assert_eq!(glibc.iter().filter(|d| d.code == "L007").count(), 1);
        assert!(lint_named(&index, "app").iter().all(|d| d.code != "L007"));
        assert!(
            has(
                &lint_named(&index, "sneaky"),
                "L007",
                LintLevel::Error,
                "'exp-multi' (tier 'testing')"
            ),
            "bare output dependency escaped the tier check"
        );
        assert!(has(
            &lint_named(&index, "boot"),
            "L007",
            LintLevel::Error,
            "mvp build_deps on 'exp'"
        ));
        assert!(has(
            &lint_named(&index, "odd"),
            "L007",
            LintLevel::Error,
            "tier 'unstable'"
        ));
        assert!(has(
            &lint_named(&index, "untiered"),
            "L007",
            LintLevel::Warning,
            "declares no tier"
        ));
    }

    #[test]
    fn roots_without_tier_policy_skip_tier_checks() {
        let temp = tempfile::tempdir().unwrap();
        write(&temp.path().join("demo/plan.toml"), &plan_toml("demo", ""));
        let index = PlanIndex::discover(&[temp.path().to_path_buf()]).unwrap();
        assert!(lint_named(&index, "demo").is_empty());
    }

    #[test]
    fn reports_cross_root_shadowing() {
        let temp = tempfile::tempdir().unwrap();
        let high = temp.path().join("high");
        let low = temp.path().join("low");
        write(&high.join("zlib/plan.toml"), &plan_toml("zlib", ""));
        let hidden = low.join("zlib/plan.toml");
        write(&hidden, &plan_toml("zlib", ""));
        let index = PlanIndex::discover(&[high, low]).unwrap();
        let diags = lint_repository(&index).unwrap();
        assert!(
            has(
                &diags,
                "L008",
                LintLevel::Warning,
                &hidden.display().to_string()
            ),
            "{diags:?}"
        );
    }

    #[test]
    fn reports_hardcoded_version_in_source_url() {
        let toml_str = r#"
[plan]
name = "demo"
version = "1.2.3"
release = 1
description = "Demonstration part"
license = "MIT"
arch = "x86_64"

[[sources]]
type = "http"
url = "https://example.com/demo-1.2.3.tar.gz"
sha256 = "SKIP"
"#;
        let manifest = PlanManifest::parse(toml_str).unwrap();
        let diags = lint_manifest(&manifest);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code, "L001");
        assert!(diags[0].message.contains("hardcoded version '1.2.3'"));
    }

    #[test]
    fn accepts_supported_variables() {
        let toml_str = r#"
[plan]
name = "demo"
version = "1.2.3"
release = 1
description = "Demonstration part with proper description"
license = "MIT"
arch = "x86_64"

[[sources]]
type = "http"
url = "https://example.com/demo-${VERSION}.tar.gz"
sha256 = "SKIP"

[pipeline.compile]
script = "make DESTDIR=${STAGING_DIR} install"
"#;
        let manifest = PlanManifest::parse(toml_str).unwrap();
        let diags = lint_manifest(&manifest);
        assert!(diags.is_empty());
    }
}
