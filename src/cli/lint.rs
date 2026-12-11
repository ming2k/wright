use clap::Args;

#[cfg(with_handlers)]
use crate::config::GlobalConfig;
#[cfg(with_handlers)]
use crate::error::Result;

#[derive(Args)]
#[command(
    long_about = "Validate plan.toml syntax, schema, and dependency graph invariants statically.\n\n\
                  Purely static: never touches the installed-state database or live filesystem. \
                  For live deployed-file checksum verification, use `wright doctor --verify`."
)]
pub struct LintArgs {
    /// Plan names or paths to validate (all plans if omitted)
    #[arg(value_name = "TARGET")]
    pub targets: Vec<String>,
}

#[cfg(with_handlers)]
pub async fn run(args: LintArgs, config: &GlobalConfig) -> Result<()> {
    crate::operations::lint::execute_lint(args.targets, config).await
}
