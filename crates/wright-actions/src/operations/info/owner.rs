use std::path::{Path, PathBuf};

use crate::error::{Diagnostic, Result, WrightError};
use wright_registry::database::ReadOnlyDb;

pub async fn execute_owner(db: &ReadOnlyDb, paths: &[PathBuf], json: bool) -> Result<()> {
    let multi = paths.len() > 1;
    let mut missing = Vec::new();
    let mut results: Vec<serde_json::Value> = Vec::new();

    for input in paths {
        let resolved = normalize_path(input);
        let lookup = resolved.to_string_lossy();

        let owners = db
            .find_all_owners(&lookup)
            .await
            .map_err(|e| WrightError::context(format!("failed to query owner of {}", lookup), e))?;

        if owners.is_empty() {
            missing.push(lookup.to_string());
        }

        if json {
            results.push(serde_json::json!({ "path": lookup, "owners": owners }));
        } else {
            for owner in &owners {
                if multi {
                    crate::outln!("{}: {}", lookup, owner);
                } else {
                    crate::outln!("{}", owner);
                }
            }
        }
    }

    if json {
        crate::operations::print_json(&results)?;
    }

    if !missing.is_empty() {
        let mut diagnostic =
            Diagnostic::new("one or more paths are not owned by any deployed part")
                .help("check the path spelling or inspect `wright info <target> --files`");
        if !json {
            diagnostic = diagnostic.notes(missing);
        }
        return Err(WrightError::diagnostic(diagnostic));
    }
    Ok(())
}

fn normalize_path(input: &Path) -> PathBuf {
    let absolute = if input.is_absolute() {
        input.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(input))
            .unwrap_or_else(|_| input.to_path_buf())
    };
    std::fs::canonicalize(&absolute).unwrap_or(absolute)
}
