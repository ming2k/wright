use std::path::Path;

use crate::error::{Result, WrightError};
use crate::identify::{Identifier, ResolvedTarget};
use crate::util::timing::WorkflowTiming;
use wright_registry::database::ReadOnlyDb;

/// Options for scoped read-only health checks (`wright doctor [TARGET]`).
pub struct CheckRequest<'a> {
    pub db: &'a ReadOnlyDb,
    pub root_dir: &'a Path,
    pub target: Option<&'a str>,
    pub deep: bool,
    pub integrity_only: bool,
    pub check_files: bool,
    pub json: bool,
}

/// Scoped health check backing `wright doctor [TARGET]` flags.
///
/// Exit semantics: returns `WrightError::DependencyError` when any
/// problem is found, so the CLI dispatch layer maps to a non-zero exit.
pub async fn execute_check(request: CheckRequest<'_>) -> Result<()> {
    let CheckRequest {
        db,
        root_dir,
        target,
        deep,
        integrity_only,
        check_files,
        json,
    } = request;
    let t0 = WorkflowTiming::new();

    // The optional target goes through the universal plan/output
    // identifier: plan-level targets check every deployed output of the
    // plan, output-level targets check a single part.
    let (filter, scope) = match target {
        Some(target) => {
            let ident = Identifier::parse(target)?;
            match crate::identify::resolve(db, &ident).await? {
                ResolvedTarget::Output { part } => {
                    let scope = format!("part '{}'", part.name);
                    (Some(vec![part.name.clone()]), scope)
                }
                ResolvedTarget::Plan { plan, parts } => {
                    let names = parts.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
                    (Some(names), plan.name)
                }
            }
        }
        None => (None, "registry".to_string()),
    };

    let outcome = super::health::run_standard_checks(
        db,
        root_dir,
        filter.as_deref(),
        deep,
        integrity_only,
        check_files,
    )
    .await?;

    if json {
        let report = serde_json::json!({
            "scope": scope,
            "mode": json_mode_label(deep, check_files, integrity_only),
            "issue_count": outcome.total_issues,
            "issues": outcome.issues,
        });
        crate::operations::print_json(&report)?;
    }

    if outcome.total_issues == 0 {
        let mode = check_mode_label(deep, check_files, integrity_only);
        crate::cli_action!(
            "done",
            "{} {} clean  {}",
            scope,
            mode,
            crate::util::timing::format_duration(t0.elapsed()),
        );
        return Ok(());
    }

    let flag = error_flag_label(deep, check_files);
    Err(WrightError::DependencyError(format!(
        "doctor{} found {} issue(s)",
        flag, outcome.total_issues,
    )))
}

fn check_mode_label(deep: bool, check_files: bool, integrity_only: bool) -> &'static str {
    if integrity_only {
        "(integrity)"
    } else if deep {
        "(integrity + deps + ELF)"
    } else if check_files {
        "(integrity + files + deps)"
    } else {
        "(integrity + deps)"
    }
}

fn json_mode_label(deep: bool, check_files: bool, integrity_only: bool) -> &'static str {
    if integrity_only {
        "integrity"
    } else if deep {
        "integrity+deps+elf"
    } else if check_files {
        "integrity+files+deps"
    } else {
        "integrity+deps"
    }
}

fn error_flag_label(deep: bool, check_files: bool) -> &'static str {
    if deep {
        " --deep"
    } else if check_files {
        " --files"
    } else {
        ""
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wright_registry::database::{FileEntry, FileType, InstalledDb, NewPart, NewPlan};

    async fn test_db() -> InstalledDb {
        InstalledDb::open_in_memory().await.unwrap()
    }

    /// Insert a plan with deployed outputs, each owning one file so a
    /// `--files` check against an empty root reports one issue per output.
    async fn add_plan(db: &InstalledDb, name: &str, outputs: &[&str]) {
        let plan_id = db
            .insert_plan(NewPlan {
                name,
                ..Default::default()
            })
            .await
            .unwrap();
        for output in outputs {
            let part_id = db
                .insert_part(NewPart {
                    name: output,
                    plan_id,
                    ..Default::default()
                })
                .await
                .unwrap();
            db.insert_files(
                part_id,
                &[FileEntry {
                    path: format!("/usr/bin/{}", output),
                    file_hash: None,
                    file_type: FileType::File,
                    file_mode: None,
                    file_size: None,
                    is_config: false,
                }],
            )
            .await
            .unwrap();
        }
    }

    /// Run a `--files` check against a root where every deployed file is
    /// missing; the failure message carries the issue count.
    async fn check_files_failure(db: &InstalledDb, target: Option<&str>) -> String {
        let err = execute_check(CheckRequest {
            db,
            root_dir: Path::new("/nonexistent-root"),
            target,
            deep: false,
            integrity_only: false,
            check_files: true,
            json: false,
        })
        .await
        .unwrap_err();
        let WrightError::DependencyError(msg) = err else {
            panic!("expected dependency error, got: {}", err);
        };
        msg
    }

    #[tokio::test]
    async fn check_plan_target_checks_every_output() {
        let db = test_db().await;
        add_plan(&db, "llvm", &["clang", "lld"]).await;
        add_plan(&db, "zlib", &["zlib"]).await;

        // Both of llvm's outputs are checked; zlib stays out of scope.
        for target in ["llvm", "llvm:*"] {
            let msg = check_files_failure(&db, Some(target)).await;
            assert!(
                msg.contains("2 issue(s)"),
                "plan target covers both outputs: {}",
                msg
            );
        }

        // No target keeps the registry-level scope: all three parts.
        let msg = check_files_failure(&db, None).await;
        assert!(
            msg.contains("3 issue(s)"),
            "registry scope covers every part: {}",
            msg
        );
    }

    #[tokio::test]
    async fn check_output_target_checks_one_part() {
        let db = test_db().await;
        add_plan(&db, "llvm", &["clang", "lld"]).await;

        for target in ["clang", "llvm:clang"] {
            let msg = check_files_failure(&db, Some(target)).await;
            assert!(
                msg.contains("1 issue(s)"),
                "output target covers one part: {}",
                msg
            );
        }
    }

    #[tokio::test]
    async fn check_rejects_cross_plan_ambiguous_bare_name() {
        let db = test_db().await;
        add_plan(&db, "a", &["x"]).await;
        add_plan(&db, "x", &["y"]).await;

        let err = execute_check(CheckRequest {
            db: &db,
            root_dir: Path::new("/"),
            target: Some("x"),
            deep: false,
            integrity_only: false,
            check_files: true,
            json: false,
        })
        .await
        .unwrap_err();
        assert!(
            err.to_string().starts_with("ambiguous target 'x'"),
            "expected ambiguous target, got: {}",
            err
        );
    }

    #[tokio::test]
    async fn check_plan_without_outputs_is_not_found() {
        let db = test_db().await;
        add_plan(&db, "empty", &[]).await;

        let err = execute_check(CheckRequest {
            db: &db,
            root_dir: Path::new("/"),
            target: Some("empty"),
            deep: false,
            integrity_only: false,
            check_files: false,
            json: false,
        })
        .await
        .unwrap_err();
        assert!(
            matches!(err, WrightError::PartNotFound(_)),
            "expected part not found, got: {}",
            err
        );
    }
}
