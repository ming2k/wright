use clap::{Args, Subcommand};
use std::path::PathBuf;

#[cfg(with_handlers)]
use crate::cli::common::Context;
#[cfg(with_handlers)]
use crate::error::Result;

const WRIGHT_DB_AFTER_HELP: &str = "\
Examples:
  wright db repair
  wright db repair --from-store -n
  wright db snapshot
  wright db snapshot /backup/wright.db.bak
  wright db restore /backup/wright.db.bak
  wright db provide glibc 2.41";

#[derive(Args)]
#[command(
    long_about = "Manage the installed-state registry database (ADR-0043, ADR-0069).\n\n\
                  Subcommands cover registry recovery, consistent snapshots, restoration \
                  from backup, and registering externally provided parts.",
    after_help = WRIGHT_DB_AFTER_HELP
)]
pub struct DbArgs {
    #[command(subcommand)]
    pub command: DbCommands,
}

#[derive(Subcommand)]
pub enum DbCommands {
    /// Rebuild the registry index from sealed part archives in inventory
    Repair(DbRepairArgs),

    /// Write a consistent standalone snapshot of the registry database
    Snapshot(DbSnapshotArgs),

    /// Replace the registry database with a previously written snapshot
    Restore(DbRestoreArgs),

    /// Mark a part as externally provided to satisfy dependency checks
    Provide(DbProvideArgs),
}

#[derive(Args)]
pub struct DbRepairArgs {
    /// Include orphaned copies in the CAS store during repair
    #[arg(long)]
    pub from_store: bool,

    /// Preview repair actions without modifying the registry
    #[arg(short = 'n', long)]
    pub dry_run: bool,

    /// Emit a machine-readable JSON report
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct DbSnapshotArgs {
    /// Destination path for the snapshot (defaults to `<db>.backup`)
    #[arg(value_name = "PATH")]
    pub output: Option<PathBuf>,

    /// Emit a machine-readable JSON report
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct DbRestoreArgs {
    /// Snapshot file to restore from
    #[arg(value_name = "BACKUP")]
    pub backup: PathBuf,
}

#[derive(Args)]
pub struct DbProvideArgs {
    /// Part name (omit if piping or using --file)
    #[arg(value_name = "PART")]
    pub name: Option<String>,

    /// Part version (omit if piping or using --file)
    #[arg(value_name = "VERSION")]
    pub version: Option<String>,

    /// Read 'name version' pairs from a file (one per line)
    #[arg(long, value_name = "FILE")]
    pub file: Option<PathBuf>,
}

#[cfg(with_handlers)]
pub async fn run(args: DbArgs, ctx: &Context<'_>) -> Result<()> {
    match args.command {
        DbCommands::Repair(repair) => {
            let _wright_lock = if repair.dry_run {
                None
            } else {
                Some(ctx.exclusive_command_lock()?)
            };
            let db = if repair.dry_run {
                None
            } else {
                crate::operations::clean::recover_interrupted_purge(ctx.config(), &ctx.db_path)?;
                Some(ctx.open_db().await?)
            };
            crate::operations::db::execute_repair(
                ctx.config(),
                &ctx.root_dir,
                db.as_ref(),
                repair.from_store,
                repair.dry_run,
                repair.json,
            )
            .await
        }
        DbCommands::Snapshot(snapshot) => {
            let db = ctx.open_db().await?;
            crate::operations::db::execute_snapshot(
                &db,
                &ctx.db_path,
                snapshot.output.as_deref(),
                snapshot.json,
            )
            .await
        }
        DbCommands::Restore(restore) => {
            let _wright_lock = ctx.exclusive_command_lock()?;
            let file_name = ctx
                .db_path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("wright.db");
            let _db_lock = crate::util::lock::acquire_lock(
                &crate::util::lock::lock_dir_from_db(&ctx.db_path),
                crate::util::lock::LockIdentity::Database(file_name),
                crate::util::lock::LockMode::Exclusive,
            )
            .map_err(|e| crate::error::WrightError::context("failed to lock database", e))?;
            crate::operations::db::execute_restore(&restore.backup, &ctx.db_path)
        }
        DbCommands::Provide(provide) => {
            let (_, _lock) = ctx.ensure_lock_and_part_store()?;
            let db = ctx.open_db().await?;
            crate::operations::db::execute_provide(
                &db,
                provide.name.as_deref(),
                provide.version.as_deref(),
                provide.file.as_deref(),
            )
            .await
        }
    }
}
