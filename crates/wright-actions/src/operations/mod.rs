pub mod audit;
pub mod build;
mod cache_purge;
pub mod check;
pub mod clean;
pub mod dbadmin;
pub mod doctor;
pub mod drive;
pub mod files;
pub mod health;
pub mod history;
pub mod image;
pub mod install;
pub mod launch;
pub mod lint;
pub mod list;
pub mod merge;
pub mod owner;
pub mod package;
pub mod plan;
pub mod provide;
pub mod remove;
pub mod resolve;
pub mod storage;
pub mod upgrade;

mod plan_drift;
mod targets;

/// Serialize `value` as pretty JSON to stdout — the shared `--json` output
/// path for query commands.
pub(crate) fn print_json<T: serde::Serialize>(value: &T) -> crate::error::Result<()> {
    let text = serde_json::to_string_pretty(value)
        .map_err(|e| crate::error::WrightError::context("serialize json output", e))?;
    crate::outln!("{}", text);
    Ok(())
}
