use std::collections::HashMap;

use crate::error::{Diagnostic, Result, WrightError};
use crate::identify::{Identifier, resolve};
use wright_registry::database::{Origin, PartWithPlan, ReadOnlyDb};

/// One `wright list` invocation.
pub struct ListRequest<'a> {
    /// Optional deployed target that narrows the row set before projection.
    pub target: Option<&'a str>,
    pub long: bool,
    pub filter: Option<&'a str>,
    pub json: bool,
    pub plan_only: bool,
    pub part_only: bool,
}

pub async fn execute_list(db: &ReadOnlyDb, request: ListRequest<'_>) -> Result<()> {
    let parts = select_parts(db, &request).await?;

    if request.json {
        if request.plan_only {
            let out: Vec<serde_json::Value> = unique_plans(&parts)
                .iter()
                .map(|plan| {
                    serde_json::json!({
                        "name": plan.name,
                        "version": plan.version,
                        "release": plan.release,
                        "epoch": plan.epoch,
                        "arch": plan.arch,
                    })
                })
                .collect();
            return super::print_json(&out);
        }
        let out: Vec<serde_json::Value> = parts
            .iter()
            .map(|part| {
                serde_json::json!({
                    "target": format!("{}:{}", part.plan_name, part.name),
                    "name": part.name.as_str(),
                    "version": part.version.as_str(),
                    "release": part.release,
                    "epoch": part.epoch,
                    "arch": part.arch.as_str(),
                    "origin": part.origin.to_string(),
                    "plan_name": part.plan_name.as_str(),
                })
            })
            .collect();
        return super::print_json(&out);
    }

    if parts.is_empty() {
        // A resolved target or a graph filter selected no rows; stay quiet
        // instead of claiming the registry is empty.
        if request.filter.is_none() && request.target.is_none() {
            if request.plan_only {
                crate::cli_output!("no plans deployed");
            } else {
                crate::cli_output!("no parts deployed");
            }
        }
        return Ok(());
    }

    let lines = if request.plan_only {
        format_plans(&unique_plans(&parts), request.long)
    } else if request.part_only {
        format_parts(&parts, request.long)
    } else {
        let plan_counts =
            if request.target.is_none() && request.filter.unwrap_or("").trim().is_empty() {
                plan_output_counts(&parts)
            } else {
                plan_output_counts(&db.list_parts().await?)
            };
        format_targets(&parts, &plan_counts, request.long)
    };
    for line in lines {
        crate::outln!("{}", line);
    }
    Ok(())
}

/// Resolve the optional target, apply the graph filter, and return the rows
/// the projection renders.
async fn select_parts(db: &ReadOnlyDb, request: &ListRequest<'_>) -> Result<Vec<PartWithPlan>> {
    let scoped_parts = match request.target {
        Some(target) => {
            let ident = Identifier::parse(target)?;
            let resolved = resolve(db, &ident).await.map_err(|error| match error {
                WrightError::PartNotFound(message) => WrightError::diagnostic(
                    Diagnostic::new(message).help("run `wright list` to see deployed targets"),
                ),
                other => other,
            })?;
            Some(
                resolved
                    .parts()
                    .iter()
                    .map(|part| part.name.clone())
                    .collect::<Vec<_>>(),
            )
        }
        None => None,
    };

    let filter_str = request.filter.unwrap_or("").trim().to_lowercase();
    let mut parts = if filter_str == "provided" {
        db.get_provided_parts().await?
    } else if filter_str == "orphan" || filter_str == "orphans" {
        db.get_orphan_parts().await?
    } else if filter_str == "leaf" || filter_str == "roots" || filter_str == "root" {
        db.get_root_parts().await?
    } else {
        let all = db.list_parts().await?;
        if filter_str.is_empty() {
            all
        } else {
            all.into_iter()
                .filter(|p| {
                    p.name.to_lowercase().contains(&filter_str)
                        || p.plan_name.to_lowercase().contains(&filter_str)
                        || format!("{}:{}", p.plan_name, p.name)
                            .to_lowercase()
                            .contains(&filter_str)
                })
                .collect()
        }
    };
    if let Some(scoped_parts) = &scoped_parts {
        parts.retain(|part| scoped_parts.contains(&part.name));
    }
    Ok(parts)
}

/// Plan identity plus its version tuple, read off a part row (the version
/// columns live on the plan row since schema V8).
struct PlanSummary<'a> {
    name: &'a str,
    version: &'a str,
    release: i64,
    epoch: i64,
    arch: &'a str,
}

/// One entry per plan, ordered by plan name. A plan is dropped from the
/// registry when its last part is removed, so the part list is the source
/// of truth for which plans are deployed.
fn unique_plans<'a>(parts: &'a [PartWithPlan]) -> Vec<PlanSummary<'a>> {
    let mut plans: Vec<PlanSummary<'a>> = Vec::new();
    for part in parts {
        if plans.iter().any(|plan| plan.name == part.plan_name) {
            continue;
        }
        plans.push(PlanSummary {
            name: part.plan_name.as_str(),
            version: part.version.as_str(),
            release: part.release,
            epoch: part.epoch,
            arch: part.arch.as_str(),
        });
    }
    plans.sort_by(|a, b| a.name.cmp(b.name));
    plans
}

fn ver_rel_arch(version: &str, release: i64, arch: &str) -> String {
    if version.is_empty() {
        format!("{}-{}", release, arch)
    } else {
        format!("{}-{}-{}", version, release, arch)
    }
}

fn plan_output_counts(parts: &[PartWithPlan]) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for part in parts {
        *counts.entry(part.plan_name.clone()).or_insert(0) += 1;
    }
    counts
}

/// Format a target identifier for human-readable output: collapse `plan:output`
/// to bare `plan` when the plan has exactly one deployed output sharing its own
/// name (consistent with ADR-0063); keep `plan:output` for split plans and
/// differently named outputs.
fn format_target_id(part: &PartWithPlan, plan_counts: &HashMap<String, usize>) -> String {
    if part.plan_name == part.name && plan_counts.get(&part.plan_name).copied() == Some(1) {
        part.name.clone()
    } else {
        format!("{}:{}", part.plan_name, part.name)
    }
}

/// Default view: target identifiers (`plan` for single-output same-named plans,
/// `plan:output` for multi-output plans or differently named outputs).
fn format_targets(
    parts: &[PartWithPlan],
    plan_counts: &HashMap<String, usize>,
    long: bool,
) -> Vec<String> {
    if !long {
        return parts
            .iter()
            .map(|part| format_target_id(part, plan_counts))
            .collect();
    }
    let rows: Vec<(String, String, String)> = parts
        .iter()
        .map(|part| {
            let target = format_target_id(part, plan_counts);
            let origin = if part.origin == Origin::External {
                "external".to_string()
            } else {
                part.origin.to_string()
            };
            let ver = if part.origin == Origin::External {
                if part.version.is_empty() {
                    "-".to_string()
                } else {
                    part.version.clone()
                }
            } else {
                ver_rel_arch(&part.version, part.release, &part.arch)
            };
            (origin, target, ver)
        })
        .collect();
    let origin_w = rows.iter().map(|r| r.0.len()).max().unwrap_or(0);
    let target_w = rows.iter().map(|r| r.1.len()).max().unwrap_or(0).min(24);
    rows.into_iter()
        .map(|(origin, target, ver)| {
            let t_pad = " ".repeat(target_w.saturating_sub(target.len()));
            format!("{origin:<origin_w$}  {target}{t_pad}  {ver}")
        })
        .collect()
}

/// Flat plan names, one per line (pipe-friendly).
fn format_plans(plans: &[PlanSummary<'_>], long: bool) -> Vec<String> {
    if !long {
        return plans.iter().map(|plan| plan.name.to_string()).collect();
    }
    let name_w = plans.iter().map(|p| p.name.len()).max().unwrap_or(0).min(24);
    plans
        .iter()
        .map(|plan| {
            let pad = " ".repeat(name_w.saturating_sub(plan.name.len()));
            format!(
                "{}{pad}  {}",
                plan.name,
                ver_rel_arch(plan.version, plan.release, plan.arch)
            )
        })
        .collect()
}

/// Flat part names, one per line (pipe-friendly).
fn format_parts(parts: &[PartWithPlan], long: bool) -> Vec<String> {
    if !long {
        return parts.iter().map(|part| part.name.clone()).collect();
    }
    let rows: Vec<(String, String, String, String)> = parts
        .iter()
        .map(|part| {
            if part.origin == Origin::External {
                let ver = if part.version.is_empty() {
                    "-".to_string()
                } else {
                    part.version.clone()
                };
                ("external".to_string(), part.name.clone(), ver, String::new())
            } else {
                (
                    part.origin.to_string(),
                    part.name.clone(),
                    ver_rel_arch(&part.version, part.release, &part.arch),
                    format!("{} {}", part.plan_name, part.version),
                )
            }
        })
        .collect();
    let origin_w = rows.iter().map(|r| r.0.len()).max().unwrap_or(0);
    let name_w = rows.iter().map(|r| r.1.len()).max().unwrap_or(0).min(24);
    let ver_w = rows.iter().map(|r| r.2.len()).max().unwrap_or(0).min(24);
    rows.into_iter()
        .map(|(origin, name, ver, extra)| {
            let n_pad = " ".repeat(name_w.saturating_sub(name.len()));
            if extra.is_empty() {
                format!("{origin:<origin_w$}  {name}{n_pad}  {ver}")
            } else {
                let v_pad = " ".repeat(ver_w.saturating_sub(ver.len()));
                format!("{origin:<origin_w$}  {name}{n_pad}  {ver}{v_pad}  {extra}")
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use wright_registry::database::{InstalledDb, NewPart, NewPlan};

    async fn test_db() -> InstalledDb {
        InstalledDb::open_in_memory().await.unwrap()
    }

    async fn add_plan(db: &InstalledDb, name: &str, version: &str, outputs: &[&str]) {
        let plan_id = db
            .insert_plan(NewPlan {
                name,
                version,
                release: 1,
                arch: "x86_64",
                ..Default::default()
            })
            .await
            .unwrap();
        for output in outputs {
            db.insert_part(NewPart {
                name: output,
                plan_id,
                ..Default::default()
            })
            .await
            .unwrap();
        }
    }

    #[tokio::test]
    async fn default_target_view_collapses_single_same_named_output() {
        let db = test_db().await;
        add_plan(&db, "llvm", "20.1.0", &["clang", "lld"]).await;
        add_plan(
            &db,
            "networkmanager",
            "1.44.0",
            &["libnm", "networkmanager"],
        )
        .await;
        add_plan(&db, "optics", "0.2.0", &["flux"]).await;
        add_plan(&db, "zlib", "1.3.1", &["zlib"]).await;

        let parts = db.list_parts().await.unwrap();
        let counts = plan_output_counts(&parts);
        let lines = format_targets(&parts, &counts, false);
        assert_eq!(
            lines,
            [
                "llvm:clang",
                "optics:flux",
                "networkmanager:libnm",
                "llvm:lld",
                "networkmanager:networkmanager",
                "zlib",
            ]
        );
    }

    #[tokio::test]
    async fn narrowed_multi_output_same_named_part_stays_qualified() {
        let db = test_db().await;
        add_plan(
            &db,
            "networkmanager",
            "1.44.0",
            &["libnm", "networkmanager"],
        )
        .await;

        let all = db.list_parts().await.unwrap();
        let counts = plan_output_counts(&all);
        let narrowed = select_parts(&db, &request(Some("networkmanager:networkmanager"), None))
            .await
            .unwrap();
        let lines = format_targets(&narrowed, &counts, false);
        assert_eq!(lines, ["networkmanager:networkmanager"]);
    }

    #[tokio::test]
    async fn target_long_view_adds_origin_and_version_per_target() {
        let db = test_db().await;
        add_plan(&db, "zlib", "1.3.1", &["zlib"]).await;

        let parts = db.list_parts().await.unwrap();
        let counts = plan_output_counts(&parts);
        let lines = format_targets(&parts, &counts, true);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].starts_with("manual"));
        assert!(lines[0].contains(" zlib "));
        assert!(!lines[0].contains("zlib:zlib"));
        assert!(lines[0].contains("1.3.1-1-x86_64"));
    }

    #[tokio::test]
    async fn plan_only_view_lists_each_plan_once() {
        let db = test_db().await;
        add_plan(&db, "llvm", "20.1.0", &["clang", "lld"]).await;
        add_plan(&db, "zlib", "1.3.1", &["zlib"]).await;

        let parts = db.list_parts().await.unwrap();
        let lines = format_plans(&unique_plans(&parts), false);
        assert_eq!(lines, ["llvm", "zlib"]);

        let long_lines = format_plans(&unique_plans(&parts), true);
        assert!(long_lines[0].contains("llvm"));
        assert!(long_lines[0].contains("20.1.0-1-x86_64"));
    }

    #[tokio::test]
    async fn part_only_view_keeps_flat_one_per_line_output() {
        let db = test_db().await;
        add_plan(&db, "llvm", "20.1.0", &["clang", "lld"]).await;
        add_plan(&db, "zlib", "1.3.1", &["zlib"]).await;

        let parts = db.list_parts().await.unwrap();
        let lines = format_parts(&parts, false);
        assert_eq!(lines, ["clang", "lld", "zlib"]);

        let long_lines = format_parts(&parts, true);
        assert!(long_lines[0].contains("clang"));
        assert!(long_lines[0].contains("llvm 20.1.0"));
    }

    fn request<'a>(target: Option<&'a str>, filter: Option<&'a str>) -> ListRequest<'a> {
        ListRequest {
            target,
            long: false,
            filter,
            json: false,
            plan_only: false,
            part_only: false,
        }
    }

    #[tokio::test]
    async fn execute_list_accepts_all_views_filters_and_json() {
        let db = test_db().await;
        add_plan(&db, "llvm", "20.1.0", &["clang", "lld"]).await;

        for json in [false, true] {
            for (plan_only, part_only) in [(false, false), (true, false), (false, true)] {
                for long in [false, true] {
                    execute_list(
                        &db,
                        ListRequest {
                            target: None,
                            long,
                            filter: None,
                            json,
                            plan_only,
                            part_only,
                        },
                    )
                    .await
                    .unwrap();
                }
            }
        }
        for filter in ["leaf", "provided", "orphan", "llvm"] {
            execute_list(&db, request(None, Some(filter)))
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn target_narrows_rows_through_the_universal_identifier() {
        let db = test_db().await;
        add_plan(
            &db,
            "networkmanager",
            "1.44.0",
            &["libnm", "networkmanager"],
        )
        .await;
        add_plan(&db, "zlib", "1.3.1", &["zlib"]).await;

        let all = select_parts(&db, &request(None, None)).await.unwrap();
        assert_eq!(all.len(), 3);

        let plan = select_parts(&db, &request(Some("networkmanager"), None))
            .await
            .unwrap();
        let names: Vec<&str> = plan.iter().map(|part| part.name.as_str()).collect();
        assert_eq!(names, ["libnm", "networkmanager"]);

        let output = select_parts(&db, &request(Some("networkmanager:libnm"), None))
            .await
            .unwrap();
        assert_eq!(output.len(), 1);
        assert_eq!(output[0].name, "libnm");

        let intersected = select_parts(&db, &request(Some("networkmanager"), Some("libnm")))
            .await
            .unwrap();
        assert_eq!(intersected.len(), 1);
        assert_eq!(intersected[0].name, "libnm");
    }

    #[tokio::test]
    async fn unknown_target_is_reported_as_not_found() {
        let db = test_db().await;
        add_plan(&db, "zlib", "1.3.1", &["zlib"]).await;

        let err = select_parts(&db, &request(Some("nope"), None))
            .await
            .unwrap_err();
        assert!(
            err.to_string()
                .contains("no deployed plan or output named 'nope'"),
            "unexpected error: {err}"
        );
        let WrightError::Diagnostic(diagnostic) = &err else {
            panic!("expected a structured diagnostic, got: {err}");
        };
        let help = diagnostic.diagnostic.help.as_deref().unwrap_or_default();
        assert!(
            help.contains("wright list"),
            "missing discovery hint: {help}"
        );
    }

    #[tokio::test]
    async fn execute_list_on_empty_database_is_quiet() {
        let db = test_db().await;
        for (plan_only, part_only) in [(false, false), (true, false), (false, true)] {
            execute_list(
                &db,
                ListRequest {
                    target: None,
                    long: false,
                    filter: None,
                    json: false,
                    plan_only,
                    part_only,
                },
            )
            .await
            .unwrap();
        }
    }
}
