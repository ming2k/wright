pub mod deps;
pub mod files;
pub mod history;
pub mod owner;
pub mod plan;

use std::collections::BTreeSet;

use serde::Serialize;
use wright_plan::manifest::{OutputConfig, PlanManifest};
use wright_registry::database::{PartWithPlan, ReadOnlyDb};

use crate::config::GlobalConfig;
use crate::error::{Result, WrightError};
use crate::identify::{Identifier, ResolvedTarget};
use crate::util::display::format_bytes;

#[derive(Debug, Serialize)]
struct PartInfoRecord {
    target: String,
    part: String,
    plan: String,
    installed: bool,
    version: String,
    release: i64,
    epoch: i64,
    arch: String,
    origin: Option<String>,
    installed_at: Option<String>,
    files: usize,
    size_bytes: u64,
    deps: Vec<String>,
    rdeps: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    outputs: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    conflicts: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    replaces: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
}

/// Show a compact read-only overview for one or more plan/output targets.
///
/// Queries the installed registry first via the universal plan/output
/// identifier (`plan`, `plan:*`, `output`, `plan:output`). When a target is
/// not deployed, falls back to the local plan repositories so operators can
/// inspect uninstalled plans with the same command.
pub async fn execute_info_overview(
    db: Option<&ReadOnlyDb>,
    config: &GlobalConfig,
    targets: &[String],
    json: bool,
) -> Result<()> {
    let mut records = Vec::new();

    for target in targets {
        let mut found_in_db = false;
        let is_plan_dir = std::path::Path::new(target).join("plan.toml").is_file();
        if !is_plan_dir
            && let Some(db) = db
        {
            let ident = Identifier::parse(target)?;
            match crate::identify::resolve(db, &ident).await {
                Ok(ResolvedTarget::Output { part }) => {
                    records.push(collect_installed_record(db, &part).await?);
                    found_in_db = true;
                }
                Ok(ResolvedTarget::Plan { parts, .. }) => {
                    for part in &parts {
                        records.push(collect_installed_record(db, part).await?);
                    }
                    found_in_db = true;
                }
                Err(WrightError::PartNotFound(_)) => {}
                Err(err) => return Err(err),
            }
        }

        if !found_in_db {
            let index = crate::operations::targets::plan_index(config)?;
            let manifest = crate::operations::targets::load_manifest(target, &index)?;
            records.push(collect_uninstalled_record(&manifest));
        }
    }

    if json {
        if records.len() == 1 {
            return crate::operations::print_json(&records[0]);
        }
        return crate::operations::print_json(&records);
    }

    for (idx, record) in records.iter().enumerate() {
        if idx > 0 {
            crate::outln!("");
        }
        render_record(record);
    }

    Ok(())
}

async fn collect_installed_record(db: &ReadOnlyDb, part: &PartWithPlan) -> Result<PartInfoRecord> {
    let files = db
        .get_files(part.id)
        .await
        .map_err(|e| WrightError::context("failed to read part files", e))?;
    let size_bytes: u64 = files
        .iter()
        .filter_map(|f| f.file_size)
        .filter(|&s| s > 0)
        .map(|s| s as u64)
        .sum();
    let deps: Vec<String> = db
        .get_dependencies(part.id)
        .await
        .map_err(|e| WrightError::context("failed to read dependencies", e))?
        .into_iter()
        .map(|d| match d.version_constraint {
            Some(c) if !c.is_empty() => format!("{} {}", d.name, c),
            _ => d.name,
        })
        .collect();
    let mut rdeps = db
        .get_dependents(&part.name)
        .await
        .map_err(|e| WrightError::context("failed to read dependents", e))?;
    rdeps.sort();
    rdeps.dedup();
    let conflicts = db
        .get_conflicts(part.id)
        .await
        .map_err(|e| WrightError::context("failed to read conflicts", e))?;
    let replaces = db
        .get_replaces(part.id)
        .await
        .map_err(|e| WrightError::context("failed to read replaces", e))?;

    let target = if part.plan_name == part.name {
        part.name.clone()
    } else {
        format!("{}:{}", part.plan_name, part.name)
    };

    Ok(PartInfoRecord {
        target,
        part: part.name.clone(),
        plan: part.plan_name.clone(),
        installed: true,
        version: part.version.clone(),
        release: part.release,
        epoch: part.epoch,
        arch: part.arch.clone(),
        origin: Some(part.origin.as_str().to_string()),
        installed_at: part.installed_at.clone(),
        files: files.len(),
        size_bytes,
        deps,
        rdeps,
        outputs: Vec::new(),
        conflicts,
        replaces,
        description: None,
    })
}

fn collect_uninstalled_record(manifest: &PlanManifest) -> PartInfoRecord {
    let mut deps = BTreeSet::new();
    for dep in &manifest.build_deps {
        deps.insert(dep.clone());
    }
    for dep in &manifest.link_deps {
        deps.insert(dep.clone());
    }
    for dep in &manifest.runtime_deps {
        deps.insert(dep.clone());
    }
    let mut outputs = Vec::new();
    if let Some(OutputConfig::Multi(multi)) = &manifest.outputs {
        for (name, out) in multi {
            outputs.push(name.clone());
            for dep in &out.runtime_deps {
                deps.insert(dep.clone());
            }
        }
    }

    let description = if manifest.metadata.description.is_empty() {
        None
    } else {
        Some(manifest.metadata.description.clone())
    };

    PartInfoRecord {
        target: manifest.metadata.name.clone(),
        part: manifest.metadata.name.clone(),
        plan: manifest.metadata.name.clone(),
        installed: false,
        version: manifest
            .metadata
            .version
            .clone()
            .unwrap_or_else(|| "0".to_string()),
        release: i64::from(manifest.metadata.release),
        epoch: i64::from(manifest.metadata.epoch),
        arch: manifest.metadata.arch.clone(),
        origin: None,
        installed_at: None,
        files: 0,
        size_bytes: 0,
        deps: deps.into_iter().collect(),
        rdeps: Vec::new(),
        outputs,
        conflicts: Vec::new(),
        replaces: Vec::new(),
        description,
    }
}

fn render_record(record: &PartInfoRecord) {
    let ver = if record.epoch > 0 {
        format!("{}:{}-{}", record.epoch, record.version, record.release)
    } else {
        format!("{}-{}", record.version, record.release)
    };
    let status = if record.installed {
        match &record.origin {
            Some(origin) => format!("installed ({origin})"),
            None => "installed".to_string(),
        }
    } else {
        "not installed".to_string()
    };

    crate::outln!("{:<10}  {}", "target", record.target);
    if record.plan != record.part {
        crate::outln!("{:<10}  {}", "plan", record.plan);
    }
    crate::outln!("{:<10}  {} ({})", "version", ver, record.arch);
    crate::outln!("{:<10}  {}", "status", status);
    if let Some(desc) = &record.description
        && !desc.is_empty()
    {
        crate::outln!("{:<10}  {}", "summary", desc);
    }
    if let Some(at) = &record.installed_at {
        crate::outln!("{:<10}  {}", "installed", at);
    }
    if record.installed {
        crate::outln!(
            "{:<10}  {} ({})",
            "footprint",
            format_bytes(record.size_bytes),
            if record.files == 1 {
                "1 file".to_string()
            } else {
                format!("{} files", record.files)
            }
        );
    }
    if !record.outputs.is_empty() {
        crate::outln!("{:<10}  {}", "outputs", record.outputs.join(", "));
    }
    crate::outln!(
        "{:<10}  {}",
        "deps",
        if record.deps.is_empty() {
            "none".to_string()
        } else {
            record.deps.join(", ")
        }
    );
    if record.installed {
        crate::outln!(
            "{:<10}  {}",
            "rdeps",
            if record.rdeps.is_empty() {
                "none".to_string()
            } else {
                record.rdeps.join(", ")
            }
        );
    }
    if !record.conflicts.is_empty() {
        crate::outln!("{:<10}  {}", "conflicts", record.conflicts.join(", "));
    }
    if !record.replaces.is_empty() {
        crate::outln!("{:<10}  {}", "replaces", record.replaces.join(", "));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wright_registry::database::{FileEntry, FileType, InstalledDb, NewPart, NewPlan};

    #[tokio::test]
    async fn info_overview_renders_installed_plan_and_output() {
        let db = InstalledDb::open_in_memory().await.unwrap();
        let plan_id = db
            .insert_plan(NewPlan {
                name: "zlib",
                version: "1.3.1",
                release: 1,
                epoch: 0,
                arch: "x86_64",
            })
            .await
            .unwrap();
        let part_id = db
            .insert_part(NewPart {
                name: "zlib",
                plan_id,
                ..Default::default()
            })
            .await
            .unwrap();
        db.insert_files(
            part_id,
            &[FileEntry {
                path: "/usr/lib/libz.so.1".to_string(),
                file_hash: None,
                file_type: FileType::File,
                file_mode: None,
                file_size: Some(1024),
                is_config: false,
            }],
        )
        .await
        .unwrap();

        let config = GlobalConfig::default();
        execute_info_overview(Some(&db), &config, &["zlib".to_string()], false)
            .await
            .unwrap();
        execute_info_overview(Some(&db), &config, &["zlib".to_string()], true)
            .await
            .unwrap();
    }
}
