use clap::Args;

#[cfg(with_handlers)]
use crate::cli::common::Context;
#[cfg(with_handlers)]
use crate::error::Result;

const WRIGHT_DOCTOR_AFTER_HELP: &str = "\
Examples:
  wright doctor
  wright doctor zlib
  wright doctor --deep
  wright doctor --files
  wright doctor --verify
  wright doctor --integrity-only --json
  wright doctor --drift
  wright doctor --drift --json";

#[derive(Args)]
#[command(
    long_about = "Read-only system health, integrity, dependency, ELF, checksum, and drift diagnostics (ADR-0069).\n\n\
                  By default, runs comprehensive checks across database integrity, deployed files, \
                  runtime dependencies, ELF DT_NEEDED linkage, archive closure, and boot contracts.\n\n\
                  For mutating registry maintenance (repair, snapshot, restore, provide), use `wright db`.",
    after_help = WRIGHT_DOCTOR_AFTER_HELP
)]
pub struct DoctorArgs {
    /// Restrict checks to a plan or output target (`plan`, `plan:*`, `output`, or `plan:output`)
    #[arg(value_name = "TARGET", conflicts_with = "drift")]
    pub target: Option<String>,

    /// Walk ELF DT_NEEDED entries for each deployed binary and verify providers
    #[arg(long, conflicts_with_all = ["drift", "integrity_only", "verify"])]
    pub deep: bool,

    /// Verify every deployed file recorded in the registry exists on disk
    #[arg(long = "files", conflicts_with_all = ["drift", "integrity_only", "verify"])]
    pub check_files: bool,

    /// Only run integrity checks (database integrity, file conflicts, shadowed files)
    #[arg(long, conflicts_with_all = ["drift", "deep", "check_files", "verify"])]
    pub integrity_only: bool,

    /// Verify SHA-256 checksums of deployed files against the target root
    #[arg(long, conflicts_with_all = ["drift", "deep", "check_files", "integrity_only"])]
    pub verify: bool,

    /// Walk the managed filesystem and report unowned file drift on the target root
    #[arg(long)]
    pub drift: bool,

    /// Include directories when checking drift
    #[arg(long, requires = "drift")]
    pub include_dirs: bool,

    /// Emit a machine-readable JSON report
    #[arg(long)]
    pub json: bool,
}

#[cfg(with_handlers)]
pub async fn run(args: DoctorArgs, ctx: &Context<'_>) -> Result<()> {
    use crate::operations::doctor::check::{CheckRequest, execute_check};

    if args.drift {
        let db = ctx.open_read_only().await?;
        return crate::operations::doctor::audit::execute_audit(
            &db,
            &ctx.root_dir,
            args.json,
            args.include_dirs,
        )
        .await;
    }

    if args.verify {
        let db = ctx.open_read_only().await?;
        return crate::operations::doctor::execute_verify(
            &db,
            &ctx.root_dir,
            args.target.as_deref(),
            args.json,
        )
        .await;
    }

    if args.target.is_some() || args.deep || args.check_files || args.integrity_only {
        let db = ctx.open_read_only().await?;
        return execute_check(CheckRequest {
            db: &db,
            root_dir: &ctx.root_dir,
            target: args.target.as_deref(),
            deep: args.deep,
            integrity_only: args.integrity_only,
            check_files: args.check_files,
            json: args.json,
        })
        .await;
    }

    if args.json {
        let db = ctx.open_read_only().await?;
        return execute_check(CheckRequest {
            db: &db,
            root_dir: &ctx.root_dir,
            target: None,
            deep: true,
            integrity_only: false,
            check_files: true,
            json: true,
        })
        .await;
    }

    match ctx.open_read_only().await {
        Ok(db) => crate::operations::doctor::execute_doctor(&db, &ctx.root_dir, ctx.config()).await,
        Err(e) => {
            // A damaged registry must not take `doctor` down with it.
            let reason = crate::util::diagnostic::flatten_error_causes(&e);
            crate::operations::doctor::execute_doctor_degraded(ctx.config(), &reason).await
        }
    }
}
