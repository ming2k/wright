pub mod audit;
pub mod check;
pub mod health;
pub(crate) mod plan_drift;

use std::collections::HashSet;
use std::path::Path;

use crate::config::GlobalConfig;
use crate::error::{Result, WrightError};
use wright_model::version::{self, DepRef};
use wright_part::archive::read_archive_meta;
use wright_part::system::SystemManifest;
use wright_registry::database::ReadOnlyDb;

/// Run comprehensive system health checks.
///
/// Delegates to `health::run_standard_checks` (integrity + files + deps + ELF)
/// and additionally verifies the dependency closure of archives in parts_dir.
pub async fn execute_doctor(db: &ReadOnlyDb, root_dir: &Path, config: &GlobalConfig) -> Result<()> {
    let t0 = crate::util::timing::WorkflowTiming::new();
    crate::cli_action!("check", "system health");

    let mut total_issues = self::health::run_standard_checks(
        db, root_dir, None,  // only_parts
        true,  // deep
        false, // integrity_only
        true,  // check_files
    )
    .await?
    .total_issues;

    let closure_issues = check_parts_dir_closure(config).await?;
    total_issues += closure_issues;
    total_issues += check_boot_contract(root_dir);

    // Advisory only (ADR-0023): drift means "rebuild to converge", not a
    // health failure, so it is reported without contributing to the issue
    // count that fails doctor.
    check_plan_drift(db, config).await?;

    if total_issues == 0 {
        crate::cli_action!(
            "done",
            "system clean  {}",
            crate::util::timing::format_duration(t0.elapsed())
        );
        Ok(())
    } else {
        Err(WrightError::DependencyError(format!(
            "doctor found {} issue(s)",
            total_issues
        )))
    }
}

/// Run the checks that do not need the registry, when the registry cannot be
/// opened at all (ADR-0043).
///
/// `doctor` is the command an operator reaches for *because* something is
/// wrong, so it must not be the first casualty of a damaged database. The
/// archive-closure check reads `parts_dir` directly and still runs; the
/// registry-dependent checks are skipped and reported as skipped, and the
/// command exits non-zero so a CI gate still catches the damage.
pub async fn execute_doctor_degraded(config: &GlobalConfig, reason: &str) -> Result<()> {
    let t0 = crate::util::timing::WorkflowTiming::new();
    crate::cli_action!("check", "system health (registry unavailable)");
    crate::cli_warn!("registry is unreadable: {reason}");
    crate::cli_output!(
        "  skipping registry checks (files, dependencies, ELF); \
         run `wright db repair` to rebuild or `wright db restore <snapshot>`"
    );

    let closure_issues = check_parts_dir_closure(config).await?;

    crate::cli_action!(
        "done",
        "degraded doctor: {} archive-closure issue(s)  {}",
        closure_issues,
        crate::util::timing::format_duration(t0.elapsed()),
    );

    Err(WrightError::DatabaseError(format!(
        "registry unreadable ({reason}); run `wright db repair` or `wright db restore <snapshot>`"
    )))
}

/// Verify SHA-256 checksums of deployed files against the target root.
///
/// Replaces the former `wright lint --verify` flag (ADR-0069), keeping
/// `lint` purely static while honoring `--root` and optional targets.
pub async fn execute_verify(
    db: &ReadOnlyDb,
    root_dir: &Path,
    target: Option<&str>,
    json: bool,
) -> Result<()> {
    let t0 = crate::util::timing::WorkflowTiming::new();
    let parts = match target {
        Some(target) => {
            let ident = crate::identify::Identifier::parse(target)?;
            match crate::identify::resolve(db, &ident).await? {
                crate::identify::ResolvedTarget::Output { part } => vec![part],
                crate::identify::ResolvedTarget::Plan { parts, .. } => parts,
            }
        }
        None => db.list_parts().await?,
    };

    if !json {
        crate::cli_action!("verify", "{} installed part(s)", parts.len());
    }

    let mut failed: Vec<(String, Vec<String>)> = Vec::new();
    for part in &parts {
        let issues = crate::transaction::verify_part(db, &part.name, root_dir).await?;
        if !issues.is_empty() {
            failed.push((part.name.clone(), issues));
        }
    }

    if json {
        let failures: Vec<serde_json::Value> = failed
            .iter()
            .map(|(name, issues)| serde_json::json!({ "part": name, "issues": issues }))
            .collect();
        crate::operations::print_json(&serde_json::json!({
            "scope": target.unwrap_or("registry"),
            "mode": "verify",
            "checked": parts.len(),
            "issue_count": failed.len(),
            "failures": failures,
        }))?;
    }

    if failed.is_empty() {
        if !json {
            crate::cli_action!(
                "done",
                "{} parts clean  {}",
                parts.len(),
                crate::util::timing::format_duration(t0.elapsed()),
            );
        }
        return Ok(());
    }

    if !json {
        crate::cli_warn!("{} part(s) failed verification", failed.len());
        for (name, issues) in &failed {
            crate::util::progress::term_println(&format!(
                "  {}: {}",
                crate::util::term::sanitize_single_line(name),
                crate::util::term::sanitize_single_line(&issues.join("; "))
            ));
        }
    }

    Err(WrightError::ValidationError(format!(
        "verify failed for {} part(s)",
        failed.len()
    )))
}

/// Verify the boot contract a launch persisted into the target. A target
/// without a contract (a container, a VPS userspace) is not an error; a target
/// that declared one and cannot satisfy it is.
fn check_boot_contract(root_dir: &Path) -> usize {
    match SystemManifest::boot_contract(root_dir) {
        Ok(None) => 0,
        Ok(Some(boot)) => {
            let issues = boot.verify(root_dir);
            if issues.is_empty() {
                crate::cli_action!("checked", "boot contract  ok");
                0
            } else {
                crate::cli_warn!("boot contract is not satisfied");
                for issue in &issues {
                    crate::cli_output!("  {issue}");
                }
                issues.len()
            }
        }
        Err(error) => {
            crate::cli_warn!("cannot read boot contract: {error}");
            1
        }
    }
}

/// Scan parts_dir and verify that every archive's runtime_deps can be
/// resolved to a provider archive in the same directory.
async fn check_parts_dir_closure(config: &GlobalConfig) -> Result<usize> {
    let parts_dir = &config.general.parts_dir;
    if !parts_dir.exists() {
        return Ok(0);
    }

    // Recurse: current archives live in per-plan subdirectories, older
    // ones flat at the top level. Identity comes from .PARTINFO either way.
    let mut metas = Vec::new();
    for entry in walkdir::WalkDir::new(parts_dir).into_iter().flatten() {
        let path = entry.path();
        let is_archive = path
            .file_name()
            .and_then(|f| f.to_str())
            .map(|n| n.ends_with(".wright.tar.zst"))
            .unwrap_or(false);
        if !is_archive {
            continue;
        }
        match read_archive_meta(path) {
            Ok(meta) => metas.push(meta),
            Err(e) => {
                crate::cli_warn!("skipping unreadable archive {}: {}", path.display(), e);
            }
        }
    }
    if metas.is_empty() {
        return Ok(0);
    }

    crate::cli_action!("check", "dependency closure ({} archives)", metas.len());

    // Providers are (plan, output) pairs; several plans may ship same-named
    // outputs, so a qualified dep must match its plan exactly while a bare
    // dep matches any plan's output (or plan) of that name.
    let providers: HashSet<(String, String)> = metas
        .iter()
        .map(|meta| (meta.partinfo.plan.name.clone(), meta.partinfo.name.clone()))
        .collect();

    let mut missing: Vec<String> = Vec::new();

    for meta in &metas {
        for dep in &meta.partinfo.runtime_deps {
            let dep = dep.trim();
            if dep.is_empty() {
                continue;
            }
            let Some(target) = resolve_dep_target(dep) else {
                continue;
            };
            let satisfied = match &target {
                DepTarget::Name(name) => providers
                    .iter()
                    .any(|(plan, output)| output == name || plan == name),
                DepTarget::PlanOutput { plan, output } => {
                    providers.iter().any(|(p, o)| p == plan && o == output)
                }
            };
            if !satisfied {
                missing.push(format!(
                    "{} needs {} (no provider in parts_dir)",
                    meta.partinfo.name, dep
                ));
            }
        }
    }

    if !missing.is_empty() {
        crate::cli_warn!("{} missing runtime dependencies", missing.len());
        for line in &missing {
            // Indent each finding under the warning line; one bullet per
            // missing dep keeps the output scannable.
            crate::util::progress::term_println(&format!(
                "             - {}",
                crate::util::term::sanitize_single_line(line)
            ));
        }
    }

    Ok(missing.len())
}

/// Compare each registered plan's recorded provenance against the current plan
/// on disk. A mismatch means the plan changed since its parts were sealed — the
/// installed state no longer reflects plan source.
///
/// Two independent facts are compared (ADR-0033, ADR-0055): the SHA-256 of
/// `plan.toml`, and the content-addressed per-source lines that cover the files
/// bundled beside it. Reporting only the former would call a plan up to date
/// when the only thing that changed was one of its local sources.
async fn check_plan_drift(db: &ReadOnlyDb, config: &GlobalConfig) -> Result<usize> {
    let plans = db.list_plans().await?;
    if plans.iter().all(|p| p.plan_checksum.is_none()) {
        return Ok(0);
    }

    let ledger_dir = crate::ledger::dir(config, db.db_path());
    let plan_dirs = crate::resolve::plan_search_dirs(config);
    let index = match wright_plan::discovery::PlanIndex::discover(&plan_dirs) {
        Ok(index) => index,
        Err(e) => {
            crate::cli_warn!("skipping plan drift check: {}", e);
            return Ok(0);
        }
    };

    let mut drifted: Vec<(String, Option<String>)> = Vec::new();
    for plan in &plans {
        let Some(ref recorded) = plan.plan_checksum else {
            continue;
        };
        let path = match index.path_for(&plan.name) {
            Ok(Some(path)) => path,
            Ok(None) => continue,
            Err(e) => {
                crate::cli_warn!("skipping plan drift check for {}: {}", plan.name, e);
                continue;
            }
        };
        match crate::util::checksum::sha256_file(&path) {
            Ok(current) if &current != recorded => {
                let detail = format!(
                    "{} (installed from {}…, source now {}…)",
                    plan.name,
                    &recorded[..12.min(recorded.len())],
                    &current[..12]
                );
                let diff = plan_drift_diff(&ledger_dir, &plan.name, recorded, &path);
                drifted.push((detail, diff));
                continue;
            }
            Ok(_) => {}
            Err(e) => {
                crate::cli_warn!("cannot checksum {}: {}", path.display(), e);
                continue;
            }
        }

        // plan.toml is unchanged; check the plan's other inputs.
        if let Some(recorded_sources) = &plan.source_checksums
            && let Ok(manifest) = wright_plan::manifest::PlanManifest::from_file(&path)
            && let Ok(current_sources) = self::plan_drift::current_source_provenance(&manifest)
            && self::plan_drift::source_provenance_drifted(recorded_sources, &current_sources)
                == Some(true)
        {
            drifted.push((
                format!(
                    "{} (plan.toml unchanged; a source bundled with the plan changed)",
                    plan.name
                ),
                None,
            ));
        }
    }

    if !drifted.is_empty() {
        crate::cli_warn!(
            "{} plan(s) changed since their parts were installed (advisory; rebuild to converge)",
            drifted.len()
        );
        for (line, diff) in &drifted {
            crate::util::progress::term_println(&format!(
                "             - {}",
                crate::util::term::sanitize_single_line(line)
            ));
            if let Some(diff) = diff {
                for diff_line in diff.lines() {
                    crate::util::progress::term_println(&format!(
                        "               {}",
                        crate::util::term::sanitize_single_line(diff_line)
                    ));
                }
            }
        }
    }

    Ok(drifted.len())
}

/// Unified diff between the plan-source snapshot recorded at seal time and
/// the current source on disk (ADR-0033, ledger layout ADR-0041). `None`
/// when no snapshot exists (parts sealed before snapshots) or the current
/// source cannot be read — drift reporting is advisory, so diff problems
/// degrade to the checksum line alone.
fn plan_drift_diff(
    ledger_dir: &Path,
    plan_name: &str,
    recorded: &str,
    current_path: &Path,
) -> Option<String> {
    let snapshot = wright_ledger::plan_snapshot_source(ledger_dir, plan_name, recorded)?;
    let current = std::fs::read_to_string(current_path).ok()?;
    let diff = similar::TextDiff::from_lines(&snapshot, &current)
        .unified_diff()
        .header(
            &format!(
                "installed snapshot {}…",
                &recorded[..12.min(recorded.len())]
            ),
            "current plan source",
        )
        .to_string();
    if diff.trim().is_empty() {
        None
    } else {
        Some(diff)
    }
}

/// A runtime-dep target for the closure check: either a bare name that any
/// plan's output (or plan) may satisfy, or an absolute `plan:output` pair
/// that only that plan's output satisfies.
enum DepTarget {
    Name(String),
    PlanOutput { plan: String, output: String },
}

fn resolve_dep_target(dep: &str) -> Option<DepTarget> {
    let (dep_ref, _) = version::parse_dependency(dep).ok()?;
    match version::parse_dep_ref(&dep_ref) {
        DepRef::Specific(plan, output) => Some(DepTarget::PlanOutput { plan, output }),
        DepRef::Wildcard(name) => Some(DepTarget::Name(name)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wright_registry::database::{InstalledDb, NewPlan, NewPlanProvenance, RegisterPlan};

    async fn register_plan_with_snapshot(
        db: &InstalledDb,
        ledger_dir: &Path,
        checksum: &str,
        source: &str,
    ) {
        db.ensure_plan_registered(RegisterPlan {
            plan: NewPlan {
                name: "demo",
                version: "1.0.0",
                release: 1,
                epoch: 0,
                arch: "x86_64",
            },
            provenance: Some(NewPlanProvenance {
                plan_checksum: Some(checksum),
                source_checksums: &[],
                wright_version: "test",
                isolation: "none",
            }),
        })
        .await
        .unwrap();
        wright_ledger::record_plan_snapshot(ledger_dir, "demo", checksum, source, None).unwrap();
    }

    #[tokio::test]
    async fn drift_diff_shows_snapshot_against_current_source() {
        let db = InstalledDb::open_in_memory().await.unwrap();
        let ledger = tempfile::tempdir().unwrap();
        register_plan_with_snapshot(&db, ledger.path(), "deadbeefcafe", "release = 1\n").await;

        let dir = tempfile::tempdir().unwrap();
        let plan_path = dir.path().join("plan.toml");
        std::fs::write(&plan_path, "release = 2\n").unwrap();

        let diff = plan_drift_diff(ledger.path(), "demo", "deadbeefcafe", &plan_path)
            .expect("snapshot exists, diff expected");
        assert!(diff.contains("-release = 1"), "diff was: {}", diff);
        assert!(diff.contains("+release = 2"), "diff was: {}", diff);
        assert!(
            diff.contains("installed snapshot deadbeefcafe…"),
            "diff was: {}",
            diff
        );
    }

    #[tokio::test]
    async fn drift_diff_degrades_without_snapshot() {
        let ledger = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let plan_path = dir.path().join("plan.toml");
        std::fs::write(&plan_path, "release = 2\n").unwrap();

        assert!(plan_drift_diff(ledger.path(), "demo", "nosuchchecksum", &plan_path).is_none());
    }

    #[tokio::test]
    async fn metadata_leak_is_detected_by_health_check() {
        let db = InstalledDb::open_in_memory().await.unwrap();
        let root = tempfile::tempdir().unwrap();

        // 1. Initially clean
        let (issues, found) = super::health::metadata_leak_check(&db, root.path())
            .await
            .unwrap();
        assert_eq!(issues, 0);
        assert!(found.is_empty());

        // 2. Leaked file on live root
        std::fs::write(root.path().join(".ABIINFO"), "leaked").unwrap();
        let (issues, found) = super::health::metadata_leak_check(&db, root.path())
            .await
            .unwrap();
        assert_eq!(issues, 1);
        assert!(matches!(
            found[0],
            super::health::CheckIssue::ProtocolLeak { .. }
        ));
    }
}
