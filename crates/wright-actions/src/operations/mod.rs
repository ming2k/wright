pub mod build;
pub mod clean;
pub mod db;
pub mod doctor;
pub mod image;
pub mod info;
pub mod install;
pub mod launch;
pub mod lint;
pub mod list;
pub mod remove;
pub mod upgrade;

mod cache_purge;
pub mod drive;
mod targets;

/// Serialize `value` as pretty JSON to stdout — the shared `--json` output
/// path for query commands.
pub(crate) fn print_json<T: serde::Serialize>(value: &T) -> crate::error::Result<()> {
    let text = serde_json::to_string_pretty(value)
        .map_err(|e| crate::error::WrightError::context("serialize json output", e))?;
    crate::outln!("{}", text);
    Ok(())
}
