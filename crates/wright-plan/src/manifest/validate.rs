use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use crate::error::{Result, WrightError};

use super::{OutputConfig, PipelineStage, PlanManifest};

/// Maximum length of a plan or output name.
pub const MAX_NAME_LEN: usize = 64;

/// Flat plan/output identity (ADR-0066 §3.1). `/`, `:`, `@`, whitespace and
/// uppercase are excluded: `:` separates `plan:output`, `/` would be confused
/// with a path, and `@` is reserved for repository pinning.
static NAME_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"^[a-z0-9][a-z0-9._+-]*$").unwrap());

/// Whether `name` is a valid plan or output name.
pub fn is_valid_name(name: &str) -> bool {
    name.len() <= MAX_NAME_LEN && NAME_RE.is_match(name)
}

fn validate_name(kind: &str, name: &str) -> Result<()> {
    if !NAME_RE.is_match(name) {
        return Err(WrightError::ValidationError(format!(
            "invalid {kind} name '{name}': must match [a-z0-9][a-z0-9._+-]*"
        )));
    }
    if name.len() > MAX_NAME_LEN {
        return Err(WrightError::ValidationError(format!(
            "{kind} name '{name}' must be at most {MAX_NAME_LEN} characters"
        )));
    }
    Ok(())
}

impl PlanManifest {
    pub fn validate(&self) -> Result<()> {
        validate_name("plan", &self.metadata.name)?;

        if let Some(ref tier) = self.metadata.tier
            && !crate::repo::is_valid_token(tier)
        {
            return Err(WrightError::ValidationError(format!(
                "invalid tier '{tier}': must match [a-z0-9][a-z0-9_-]*"
            )));
        }
        let mut seen_tags = HashSet::new();
        for tag in &self.metadata.tags {
            if !crate::repo::is_valid_token(tag) {
                return Err(WrightError::ValidationError(format!(
                    "invalid tag '{tag}': must match [a-z0-9][a-z0-9_-]*"
                )));
            }
            if !seen_tags.insert(tag) {
                return Err(WrightError::ValidationError(format!(
                    "duplicate tag '{tag}'"
                )));
            }
        }

        // Validate version parses if present
        if let Some(ref ver) = self.metadata.version {
            wright_model::version::Version::parse(ver)?;
        }

        if self.metadata.release == 0 {
            return Err(WrightError::ValidationError(
                "release must be >= 1".to_string(),
            ));
        }

        if self.metadata.description.is_empty() {
            return Err(WrightError::ValidationError(
                "description must not be empty".to_string(),
            ));
        }

        if self.metadata.license.is_empty() {
            return Err(WrightError::ValidationError(
                "license must not be empty".to_string(),
            ));
        }

        if self.metadata.arch.is_empty() {
            return Err(WrightError::ValidationError(
                "arch must not be empty".to_string(),
            ));
        }

        // Validate pipeline stage names
        let stages: Vec<&str> = if let Some(ref order) = self.pipeline_order {
            order.stages.iter().map(|s| s.as_str()).collect()
        } else {
            wright_model::pipeline::DEFAULT_PIPELINE_STAGES.to_vec()
        };
        let mut valid_names = std::collections::HashSet::new();
        for stage in &stages {
            valid_names.insert(stage.to_string());
            valid_names.insert(format!("pre_{}", stage));
            valid_names.insert(format!("post_{}", stage));
        }
        for key in self.pipeline.keys() {
            if !valid_names.contains(key) {
                return Err(WrightError::ValidationError(format!(
                    "unknown pipeline stage '{}'. Valid stages: {}",
                    key,
                    stages
                        .iter()
                        .filter(|s| !["fetch", "verify", "extract"].contains(s))
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                )));
            }
        }

        // Each source entry is self-contained (uri + sha256), no positional check needed

        // Validate output config
        if let Some(ref part) = self.outputs {
            match part {
                OutputConfig::Multi(parts) => {
                    let catchall_count = parts.iter().filter(|(_, s)| s.include.is_none()).count();
                    if catchall_count > 1 {
                        return Err(WrightError::ValidationError(
                            "multiple outputs have no 'include'; exactly one catch-all is allowed"
                                .to_string(),
                        ));
                    }
                    let mut output_names = std::collections::HashSet::new();
                    for (sub_name, sub_part) in parts {
                        if !output_names.insert(sub_name) {
                            return Err(WrightError::ValidationError(format!(
                                "duplicate output name '{}' in plan '{}'",
                                sub_name, self.metadata.name
                            )));
                        }
                        validate_name("output", sub_name)?;
                        if matches!(&sub_part.include, Some(v) if v.is_empty()) {
                            return Err(WrightError::ValidationError(format!(
                                "output '{}': include = [] is invalid; list patterns or omit include for the catch-all",
                                sub_name
                            )));
                        }
                        // Non-catch-all outputs must have a description
                        if sub_part.include.is_some() && sub_part.description.is_none() {
                            return Err(WrightError::ValidationError(format!(
                                "output '{}': description is required for non-catch-all outputs",
                                sub_name
                            )));
                        }
                        if let Some(ref ver) = sub_part.version {
                            wright_model::version::Version::parse(ver)?;
                        }
                        if let Some(ref rel) = sub_part.release
                            && *rel == 0
                        {
                            return Err(WrightError::ValidationError(format!(
                                "output '{}': release must be >= 1",
                                sub_name
                            )));
                        }
                        if let Some(ref backup_files) = sub_part.backup {
                            validate_backup_paths(
                                &format!("output '{}': backup", sub_name),
                                backup_files,
                            )?;
                        }
                    }
                }
            }
        } else if !self.discard.is_empty() {
            return Err(WrightError::ValidationError(
                "[[discard]] is only valid for multi-output plans".to_string(),
            ));
        }

        if let Some(ref backup) = self.backup {
            validate_backup_paths("backup", &backup.files)?;
        }

        for rule in &self.discard {
            if rule.include.is_empty() {
                return Err(WrightError::ValidationError(
                    "[[discard]].include must list at least one pattern".to_string(),
                ));
            }
            if rule.reason.trim().is_empty() {
                return Err(WrightError::ValidationError(
                    "[[discard]].reason must explain why matched files are ignored".to_string(),
                ));
            }
        }

        validate_pipeline_isolation("pipeline", &self.pipeline)?;
        if let Some(mvp) = &self.mvp {
            validate_pipeline_isolation("mvp pipeline", &mvp.pipeline)?;
        }

        // Validate deps: plan:output syntax, optional constraints, no duplicates.
        // Existence of the referenced local plan/output is checked by
        // `wright lint`, where the full local plan index is available.
        let dep_kinds = [
            ("build_deps", &self.build_deps),
            ("link_deps", &self.link_deps),
            ("runtime_deps", &self.runtime_deps),
        ];
        for (kind, deps) in &dep_kinds {
            let mut seen = HashSet::new();
            for dep in *deps {
                let trimmed = dep.trim();
                if trimmed.is_empty() {
                    return Err(WrightError::ValidationError(format!(
                        "{} contains an empty entry",
                        kind
                    )));
                }
                wright_model::version::parse_dependency_ref(trimmed)
                    .map_err(|e| WrightError::ValidationError(format!("{} entry: {}", kind, e)))?;
                if !seen.insert(trimmed) {
                    return Err(WrightError::ValidationError(format!(
                        "{} contains duplicate entry '{}'",
                        kind, trimmed
                    )));
                }
            }
        }

        Ok(())
    }
}

fn validate_pipeline_isolation(
    scope: &str,
    pipeline: &HashMap<String, PipelineStage>,
) -> Result<()> {
    for (name, stage) in pipeline {
        let Some(isolation) = stage.isolation.as_deref() else {
            continue;
        };
        if let Err(error) = isolation.parse::<wright_model::isolation::IsolationLevel>() {
            return Err(WrightError::ValidationError(format!(
                "{scope} stage '{name}': invalid isolation level '{isolation}': {error}"
            )));
        }
    }
    Ok(())
}

fn validate_backup_paths(scope: &str, files: &[String]) -> Result<()> {
    for path in files {
        if !path.starts_with('/') {
            return Err(WrightError::ValidationError(format!(
                "{scope}: path '{path}' must be absolute (start with '/')"
            )));
        }
        if path.ends_with('/') {
            return Err(WrightError::ValidationError(format!(
                "{scope}: path '{path}' must name a file, not a directory"
            )));
        }
        if path
            .split('/')
            .skip(1)
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
        {
            return Err(WrightError::ValidationError(format!(
                "{scope}: path '{path}' must be clean (no empty, '.', or '..' segments)"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan_with(name: &str, extra: &str) -> String {
        format!(
            "name = \"{name}\"\nversion = \"1.0.0\"\nrelease = 1\ndescription = \"test\"\nlicense = \"MIT\"\narch = \"x86_64\"\n{extra}"
        )
    }

    #[test]
    fn flat_name_contract() {
        for good in ["procps-ng", "g++", "python3.12", "gtk+3", "r"] {
            assert!(is_valid_name(good), "rejected {good}");
            PlanManifest::parse(&plan_with(good, "")).unwrap();
        }
        for bad in [
            "Core/procps",
            "foo:bar",
            "foo@repo",
            "Procps",
            "-bad",
            ".bad",
            "",
            "foo bar",
        ] {
            assert!(!is_valid_name(bad), "accepted {bad:?}");
            assert!(PlanManifest::parse(&plan_with(bad, "")).is_err());
        }
        assert!(!is_valid_name(&"a".repeat(MAX_NAME_LEN + 1)));
    }

    #[test]
    fn output_names_follow_the_flat_contract() {
        for bad in ["lib/x", "x:y", "x@r", "X"] {
            let toml_str = plan_with(
                "demo",
                &format!(
                    "[[output]]\nname = \"demo\"\n\n[[output]]\nname = \"{bad}\"\ndescription = \"d\"\ninclude = [\"/usr/lib/**\"]\n"
                ),
            );
            let err = PlanManifest::parse(&toml_str).unwrap_err().to_string();
            assert!(err.contains("invalid output name"), "{bad}: {err}");
        }
    }

    #[test]
    fn tier_and_tags_are_optional_and_validated() {
        let plain = PlanManifest::parse(&plan_with("demo", "")).unwrap();
        assert_eq!(plain.metadata.tier, None);
        assert!(plain.metadata.tags.is_empty());

        let tagged = PlanManifest::parse(&plan_with(
            "demo",
            "tier = \"core\"\ntags = [\"sys\", \"proc\"]",
        ))
        .unwrap();
        assert_eq!(tagged.metadata.tier.as_deref(), Some("core"));
        assert_eq!(tagged.metadata.tags, ["sys", "proc"]);

        let sectioned = PlanManifest::parse(
            "[plan]\nname = \"demo\"\nrelease = 1\ndescription = \"d\"\nlicense = \"MIT\"\narch = \"x86_64\"\ntier = \"extra\"\ntags = [\"net\"]\n",
        )
        .unwrap();
        assert_eq!(sectioned.metadata.tier.as_deref(), Some("extra"));
        assert_eq!(sectioned.metadata.tags, ["net"]);

        for bad in [
            "tier = \"\"",
            "tier = \"Core\"",
            "tags = [\"Sys\"]",
            "tags = [\"\"]",
            "tags = [\"sys\", \"sys\"]",
            "tags = [\"a.b\"]",
        ] {
            assert!(
                PlanManifest::parse(&plan_with("demo", bad)).is_err(),
                "accepted {bad}"
            );
        }
    }

    #[test]
    fn test_invalid_name() {
        let toml_str = r#"
name = "Hello"
version = "1.0.0"
release = 1
description = "test"
license = "MIT"
arch = "x86_64"
"#;
        assert!(PlanManifest::parse(toml_str).is_err());
    }

    #[test]
    fn test_bad_version() {
        let toml_str = r#"
name = "test"
version = "..."
release = 1
description = "test"
license = "MIT"
arch = "x86_64"
"#;
        assert!(PlanManifest::parse(toml_str).is_err());
    }

    #[test]
    fn test_multi_package_missing_description() {
        let toml_str = r#"
name = "test"
version = "1.0.0"
release = 1
description = "test"
license = "MIT"
arch = "x86_64"


[[output]]
name = "test"

[[output]]
name = "test-lib"
include = ["/usr/lib/**"]
"#;
        let err = PlanManifest::parse(toml_str).unwrap_err();
        assert!(err.to_string().contains("description is required"));
    }

    #[test]
    fn test_multi_package_invalid_name() {
        let toml_str = r#"
name = "test"
version = "1.0.0"
release = 1
description = "test"
license = "MIT"
arch = "x86_64"


[[output]]
name = "test"

[[output]]
name = "BadName"
description = "bad"
include = ["/usr/bin/**"]
"#;
        let err = PlanManifest::parse(toml_str).unwrap_err();
        assert!(err.to_string().contains("invalid output name"));
    }

    #[test]
    fn test_duplicate_output_name_error() {
        let toml_str = r#"
name = "test"
version = "1.0.0"
release = 1
description = "test"
license = "MIT"
arch = "x86_64"

[[output]]
name = "test-bin"
description = "test bin"
include = ["/usr/bin/**"]

[[output]]
name = "test-bin"
description = "duplicate"
include = ["/usr/lib/**"]
"#;
        let err = PlanManifest::parse(toml_str).unwrap_err();
        assert!(err.to_string().contains("duplicate output name"));
    }

    #[test]
    fn test_discard_rule_requires_reason() {
        let toml_str = r#"
name = "test"
version = "1.0.0"
release = 1
description = "test"
license = "MIT"
arch = "x86_64"

[[output]]
name = "test-bin"
description = "test bin"
include = ["/usr/bin/**"]

[[discard]]
include = ["/usr/share/doc/**"]
reason = ""
"#;
        let err = PlanManifest::parse(toml_str).unwrap_err();
        assert!(err.to_string().contains("reason"));
    }

    #[test]
    fn test_parse_pipeline_outputs_rejected() {
        let toml_str = r#"
name = "test"
version = "1.0.0"
release = 1
description = "test"
license = "MIT"
arch = "x86_64"

[pipeline.staging]
script = "true"

[pipeline.outputs]
script = "strip ${STAGING_DIR}/usr/bin/test"
"#;
        let err = PlanManifest::parse(toml_str).unwrap_err();
        let msg = format!("{}", err);
        assert!(
            msg.contains("unknown pipeline stage 'outputs'"),
            "expected validation error for 'outputs' stage, got: {}",
            msg
        );
    }

    #[test]
    fn test_backup_paths_must_be_clean_and_absolute() {
        for bad in [
            "etc/app.conf",
            "/",
            "/etc/app/",
            "/etc//app.conf",
            "/etc/../app.conf",
            "/etc/./app.conf",
        ] {
            let toml_str = format!(
                r#"
name = "test"
version = "1.0.0"
release = 1
description = "test"
license = "MIT"
arch = "x86_64"

[[output]]
backup = ["{bad}"]
"#
            );
            assert!(
                PlanManifest::parse(&toml_str).is_err(),
                "backup path '{bad}' should be rejected"
            );
        }

        let multi_bad = r#"
name = "test"
version = "1.0.0"
release = 1
description = "test"
license = "MIT"
arch = "x86_64"

[[output]]
name = "test"

[[output]]
name = "test-conf"
description = "config"
include = ["/etc/**"]
backup = ["etc/test.conf"]
"#;
        assert!(PlanManifest::parse(multi_bad).is_err());
    }
}
