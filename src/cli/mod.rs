pub mod build;
pub mod clean;
pub mod common;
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

use clap::{ArgAction, Parser, Subcommand};
#[cfg(with_handlers)]
use std::borrow::Cow;
#[cfg(with_handlers)]
use std::path::Path;
use std::path::PathBuf;

#[cfg(with_handlers)]
use crate::config::GlobalConfig;
#[cfg(with_handlers)]
use crate::error::{Result, WrightError};

#[cfg(with_handlers)]
use self::common::{Context, crash_recover, resolve_db};

#[derive(Parser)]
#[command(
    name = "wright",
    about = "Declarative, extensible, sandboxed Linux package manager",
    long_about = "Declarative, extensible, sandboxed Linux package manager",
    version,
    subcommand_required = true,
    arg_required_else_help = true
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,

    /// Path to config file
    #[arg(long, global = true, help_heading = "Global Options")]
    pub config: Option<PathBuf>,

    /// Path to database file
    #[arg(long, global = true, help_heading = "Global Options")]
    pub db: Option<PathBuf>,

    /// Alternate target root directory (required for `launch` and `image`)
    #[arg(long, global = true, value_name = "DIR", help_heading = "Global Options")]
    pub root: Option<PathBuf>,

    /// Increase log verbosity (-v, -vv)
    #[arg(long, short = 'v', global = true, action = ArgAction::Count, conflicts_with = "quiet", help_heading = "Global Options")]
    pub verbose: u8,

    /// Reduce log output (show warnings/errors only)
    #[arg(long, global = true, help_heading = "Global Options")]
    pub quiet: bool,

    /// Control ANSI colour: auto (TTY + NO_COLOR), always, or never
    #[arg(
        long,
        global = true,
        value_enum,
        default_value = "auto",
        help_heading = "Global Options"
    )]
    pub color: common::ColorModeArg,
}

#[derive(Subcommand)]
pub enum Commands {
    #[command(flatten, next_help_heading = "System Management")]
    System(SystemCommands),
    #[command(flatten, next_help_heading = "Build & Workspace")]
    Local(LocalCommands),
    #[command(flatten, next_help_heading = "Inspect & Diagnostics")]
    Inspect(InspectCommands),
}

#[derive(Subcommand)]
pub enum SystemCommands {
    /// Install plans, folios, or `.wright.tar.zst` archives onto the system
    #[command(display_order = 1)]
    Install(install::InstallArgs),

    /// Upgrade installed plans with reverse ABI dependency rebuilds
    #[command(display_order = 2)]
    Upgrade(upgrade::UpgradeArgs),

    /// Uninstall deployed parts (`plan`, `plan:*`, or `plan:output`)
    #[command(display_order = 3)]
    Remove(remove::RemoveArgs),

    /// Fill a target root from a folio manifest or plans (requires `--root`)
    #[command(display_order = 4)]
    Launch(launch::LaunchArgs),

    /// Manage the installed-state registry database (`repair`, `snapshot`, `restore`, `provide`)
    #[command(display_order = 5)]
    Db(db::DbArgs),
}

#[derive(Subcommand)]
pub enum LocalCommands {
    /// Build plans in sandboxed workspaces (and optionally `--seal` into archives)
    #[command(display_order = 10)]
    Build(build::BuildArgs),

    /// Package a launched root into a squashfs or live ISO (requires `--root`)
    #[command(display_order = 11)]
    Image(image::ImageArgs),

    /// Reclaim local disk space (build workspaces, archives, caches, and logs)
    #[command(display_order = 12)]
    Clean(clean::CleanArgs),
}

#[derive(Subcommand)]
pub enum InspectCommands {
    /// List deployed plans and parts
    #[command(display_order = 20)]
    List(list::ListArgs),

    /// Inspect targets, owned files, sealed plans, history, and dependencies
    #[command(display_order = 21)]
    Info(info::InfoArgs),

    /// Read-only system health, integrity, ELF, checksum, and drift diagnostics
    #[command(display_order = 22)]
    Doctor(doctor::DoctorArgs),

    /// Validate plan syntax and dependency graph invariants statically
    #[command(display_order = 23)]
    Lint(lint::LintArgs),
}

/// How a `--root` target's configuration relates to the host.
#[cfg(with_handlers)]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum RootMode {
    /// The target is a self-contained system: read plans, folios, executors,
    /// caches, logs, and the registry from the target root.
    Target,
    /// Keep the host configuration unchanged.
    Host,
}

/// Build a Context for a command with optional `--root`.
///
/// `recover` runs crash recovery, which mutates the database. It is `true`
/// only for mutating System-class commands that are not dry runs; Read- and
/// Local-class commands always pass `false` (ADR-0044, `[INV-PRIV-03]`).
#[cfg(with_handlers)]
async fn ctx_with_root<'a>(
    root: Option<PathBuf>,
    top_db: Option<PathBuf>,
    config: &'a GlobalConfig,
    verbose: u8,
    quiet: bool,
    recover: bool,
    mode: RootMode,
) -> Context<'a> {
    let root_dir = root.unwrap_or_else(|| PathBuf::from("/"));
    let db_path = resolve_db(Some(&root_dir), top_db, config);
    if recover {
        crash_recover(&db_path, config, &root_dir).await;
    }

    let effective = if root_dir == Path::new("/") {
        Cow::Borrowed(config)
    } else {
        match mode {
            RootMode::Target => Cow::Owned(config.rooted_for_target(&root_dir)),
            RootMode::Host => Cow::Borrowed(config),
        }
    };
    let effective = match effective {
        Cow::Owned(mut config) => {
            config.general.db_path = db_path.clone();
            Cow::Owned(config)
        }
        borrowed => borrowed,
    };

    match effective {
        Cow::Borrowed(config) => Context::new_borrowed(config, db_path, root_dir, verbose, quiet),
        Cow::Owned(config) => Context::new_owned(config, db_path, root_dir, verbose, quiet),
    }
}

#[cfg(with_handlers)]
async fn ctx_default<'a>(
    top_db: Option<PathBuf>,
    config: &'a GlobalConfig,
    verbose: u8,
    quiet: bool,
) -> Context<'a> {
    let db_path = top_db.unwrap_or_else(|| config.general.db_path.clone());
    let effective = if db_path == config.general.db_path {
        Cow::Borrowed(config)
    } else {
        Cow::Owned(config.with_db_path(&db_path))
    };
    Context {
        config: effective,
        db_path,
        root_dir: PathBuf::from("/"),
        verbose,
        quiet,
    }
}

#[cfg(with_handlers)]
pub async fn dispatch(cli: Cli, config: &GlobalConfig) -> Result<()> {
    let top_db = cli.db.clone();
    let root = cli.root.clone();
    let verbose = cli.verbose;
    let quiet = cli.quiet;

    match cli.command {
        // ── System Management (System class) ────────────────────────
        Commands::System(SystemCommands::Install(args)) => {
            let recover = !args.dry_run;
            let ctx = ctx_with_root(
                root,
                top_db,
                config,
                verbose,
                quiet,
                recover,
                RootMode::Host,
            )
            .await;
            install::run(args, &ctx).await
        }
        Commands::System(SystemCommands::Upgrade(args)) => {
            let recover = !args.dry_run;
            let ctx = ctx_with_root(
                root,
                top_db,
                config,
                verbose,
                quiet,
                recover,
                RootMode::Host,
            )
            .await;
            upgrade::run(args, &ctx).await
        }
        Commands::System(SystemCommands::Remove(args)) => {
            let recover = !args.dry_run;
            let ctx = ctx_with_root(
                root,
                top_db,
                config,
                verbose,
                quiet,
                recover,
                RootMode::Host,
            )
            .await;
            remove::run(args, &ctx).await
        }
        Commands::System(SystemCommands::Launch(args)) => {
            let target_root = root.ok_or_else(|| {
                WrightError::ValidationError(
                    "`--root <DIR>` is required for `wright launch`".into(),
                )
            })?;
            // Validation and crash recovery happen inside execute_launch after
            // target mount-point/non-empty/space checks pass.
            let ctx = ctx_with_root(
                Some(target_root),
                top_db,
                config,
                verbose,
                quiet,
                false,
                RootMode::Host,
            )
            .await;
            launch::run(args, &ctx).await
        }
        Commands::System(SystemCommands::Db(args)) => {
            let recover = match &args.command {
                db::DbCommands::Repair(r) => !r.dry_run,
                db::DbCommands::Snapshot(_) => true,
                // Never open/migrate a damaged or missing DB right before overwriting it.
                db::DbCommands::Restore(_) => false,
                db::DbCommands::Provide(_) => true,
            };
            let mode = match &args.command {
                db::DbCommands::Provide(_) => RootMode::Host,
                _ => RootMode::Target,
            };
            let ctx = ctx_with_root(root, top_db, config, verbose, quiet, recover, mode).await;
            db::run(args, &ctx).await
        }

        // ── Build & Workspace (Local class: never runs recovery) ────
        Commands::Local(LocalCommands::Build(args)) => {
            let ctx = ctx_default(top_db, config, verbose, quiet).await;
            build::run(args, &ctx).await
        }
        Commands::Local(LocalCommands::Image(args)) => {
            let target_root = root.ok_or_else(|| {
                WrightError::ValidationError(
                    "`--root <DIR>` is required for `wright image`".into(),
                )
            })?;
            image::run(args, target_root).await
        }
        Commands::Local(LocalCommands::Clean(args)) => {
            let ctx = ctx_default(top_db, config, verbose, quiet).await;
            clean::run(args, &ctx).await
        }

        // ── Inspect & Diagnostics (Read class: strictly read-only) ──
        Commands::Inspect(InspectCommands::List(args)) => {
            let ctx = ctx_with_root(
                root,
                top_db,
                config,
                verbose,
                quiet,
                false,
                RootMode::Target,
            )
            .await;
            list::run(args, &ctx).await
        }
        Commands::Inspect(InspectCommands::Info(args)) => {
            let ctx = ctx_with_root(
                root,
                top_db,
                config,
                verbose,
                quiet,
                false,
                RootMode::Target,
            )
            .await;
            info::run(args, &ctx).await
        }
        Commands::Inspect(InspectCommands::Doctor(args)) => {
            let ctx = ctx_with_root(
                root,
                top_db,
                config,
                verbose,
                quiet,
                false,
                RootMode::Target,
            )
            .await;
            doctor::run(args, &ctx).await
        }
        Commands::Inspect(InspectCommands::Lint(args)) => lint::run(args, config).await,
    }
}

#[cfg(test)]
mod tests {
    use super::{Cli, Commands, InspectCommands, LocalCommands, SystemCommands};
    use crate::cli::common::ColorModeArg;
    use crate::cli::db::DbCommands;
    use clap::Parser;
    use std::path::PathBuf;

    #[test]
    fn global_options_parse_before_and_after_subcommand() {
        let cli = Cli::try_parse_from(["wright", "list", "--color", "never", "--root", "/mnt/sys"])
            .unwrap();
        assert_eq!(cli.color, ColorModeArg::Never);
        assert_eq!(cli.root, Some(PathBuf::from("/mnt/sys")));

        let cli = Cli::try_parse_from(["wright", "--root", "/mnt/sys", "--color=always", "list"])
            .unwrap();
        assert_eq!(cli.color, ColorModeArg::Always);
        assert_eq!(cli.root, Some(PathBuf::from("/mnt/sys")));

        let cli = Cli::try_parse_from(["wright", "list"]).unwrap();
        assert_eq!(cli.color, ColorModeArg::Auto);
        assert_eq!(cli.root, None);
    }

    #[test]
    fn clean_command_parses_arguments_and_all_flag() {
        let cli =
            Cli::try_parse_from(["wright", "clean", "hello", "--archives", "--logs"]).unwrap();
        let Commands::Local(LocalCommands::Clean(args)) = cli.command else {
            panic!("expected clean command");
        };
        assert_eq!(args.plans, vec!["hello"]);
        assert!(args.archives);
        assert!(!args.stale);
        assert!(args.logs);
        assert!(!args.all);
        assert!(!args.dry_run);

        let cli = Cli::try_parse_from(["wright", "clean", "--all", "-n"]).unwrap();
        let Commands::Local(LocalCommands::Clean(args)) = cli.command else {
            panic!("expected clean command");
        };
        assert!(args.all);
        assert!(args.dry_run);
        assert!(Cli::try_parse_from(["wright", "clean", "--all", "--logs"]).is_err());
    }

    #[test]
    fn clean_stale_conflicts_with_archives() {
        assert!(Cli::try_parse_from(["wright", "clean", "--stale", "--archives"]).is_err());
        let cli = Cli::try_parse_from(["wright", "clean", "--stale", "-n"]).unwrap();
        let Commands::Local(LocalCommands::Clean(args)) = cli.command else {
            panic!("expected clean command");
        };
        assert!(args.stale);
        assert!(args.dry_run);
    }

    #[test]
    fn clean_accepts_store_sources_and_ledger() {
        let cli = Cli::try_parse_from([
            "wright",
            "clean",
            "--store",
            "--sources",
            "--older-than-days",
            "30",
            "--ledger",
            "--keep-builds",
            "5",
            "--keep-snapshots",
            "3",
        ])
        .unwrap();
        let Commands::Local(LocalCommands::Clean(args)) = cli.command else {
            panic!("expected clean command");
        };
        assert!(args.store);
        assert!(args.sources);
        assert_eq!(args.older_than_days, Some(30));
        assert!(args.ledger);
        assert_eq!(args.keep_builds, 5);
        assert_eq!(args.keep_snapshots, 3);
    }

    #[test]
    fn clean_requires_dependencies_on_subflags() {
        assert!(Cli::try_parse_from(["wright", "clean", "--older-than-days", "7"]).is_err());
        assert!(Cli::try_parse_from(["wright", "clean", "--keep-builds", "5"]).is_err());
    }

    #[test]
    fn removed_legacy_commands_are_gone() {
        for legacy in [
            "prune", "usage", "audit", "storage", "merge", "package", "seal", "check", "files",
            "owner", "plan", "history", "provide", "resolve", "graph",
        ] {
            assert!(
                Cli::try_parse_from(["wright", legacy]).is_err(),
                "legacy command `{legacy}` must be rejected"
            );
        }
    }

    #[test]
    fn removed_legacy_flags_and_collisions_are_gone() {
        assert!(Cli::try_parse_from(["wright", "clean", "--parts"]).is_err());
        assert!(Cli::try_parse_from(["wright", "install", "zlib", "--clean"]).is_err());
        assert!(Cli::try_parse_from(["wright", "upgrade", "all", "--clean"]).is_err());
        assert!(Cli::try_parse_from(["wright", "build", "zlib", "--clean"]).is_err());
        assert!(Cli::try_parse_from(["wright", "list", "-f", "leaf"]).is_err());
        assert!(Cli::try_parse_from(["wright", "install", "zlib", "--deep"]).is_err());
        assert!(Cli::try_parse_from(["wright", "upgrade", "zlib", "--deep"]).is_err());
        assert!(Cli::try_parse_from(["wright", "upgrade", "zlib", "--impact=1"]).is_err());
        assert!(Cli::try_parse_from(["wright", "info", "zlib", "--impact=1"]).is_err());
        assert!(Cli::try_parse_from(["wright", "info", "zlib", "--tree", "--json"]).is_err());
        assert!(Cli::try_parse_from(["wright", "lint", "--verify"]).is_err());
        assert!(Cli::try_parse_from(["wright", "doctor", "--repair"]).is_err());
        assert!(Cli::try_parse_from(["wright", "doctor", "--restore", "/tmp/x.bak"]).is_err());
        assert!(Cli::try_parse_from(["wright", "doctor", "--snapshot"]).is_err());
        assert!(Cli::try_parse_from(["wright", "doctor", "--audit"]).is_err());
    }

    #[test]
    fn db_subcommands_parse() {
        let cli = Cli::try_parse_from(["wright", "db", "repair", "--from-store", "-n"]).unwrap();
        let Commands::System(SystemCommands::Db(args)) = cli.command else {
            panic!("expected db");
        };
        let DbCommands::Repair(repair) = args.command else {
            panic!("expected db repair");
        };
        assert!(repair.from_store);
        assert!(repair.dry_run);

        let cli = Cli::try_parse_from(["wright", "db", "restore", "/tmp/x.bak"]).unwrap();
        let Commands::System(SystemCommands::Db(args)) = cli.command else {
            panic!("expected db");
        };
        let DbCommands::Restore(restore) = args.command else {
            panic!("expected db restore");
        };
        assert_eq!(restore.backup, PathBuf::from("/tmp/x.bak"));

        let cli = Cli::try_parse_from(["wright", "db", "snapshot", "/tmp/x.bak"]).unwrap();
        let Commands::System(SystemCommands::Db(args)) = cli.command else {
            panic!("expected db");
        };
        let DbCommands::Snapshot(snapshot) = args.command else {
            panic!("expected db snapshot");
        };
        assert_eq!(snapshot.output, Some(PathBuf::from("/tmp/x.bak")));

        let cli = Cli::try_parse_from(["wright", "db", "provide", "glibc", "2.41"]).unwrap();
        let Commands::System(SystemCommands::Db(args)) = cli.command else {
            panic!("expected db");
        };
        let DbCommands::Provide(provide) = args.command else {
            panic!("expected db provide");
        };
        assert_eq!(provide.name.as_deref(), Some("glibc"));
        assert_eq!(provide.version.as_deref(), Some("2.41"));
    }

    #[test]
    fn doctor_read_only_flags_parse() {
        let cli = Cli::try_parse_from(["wright", "doctor", "--drift", "--json"]).unwrap();
        let Commands::Inspect(InspectCommands::Doctor(args)) = cli.command else {
            panic!("expected doctor");
        };
        assert!(args.drift);
        assert!(args.json);

        let cli = Cli::try_parse_from(["wright", "doctor", "zlib", "--deep"]).unwrap();
        let Commands::Inspect(InspectCommands::Doctor(args)) = cli.command else {
            panic!("expected doctor");
        };
        assert_eq!(args.target.as_deref(), Some("zlib"));
        assert!(args.deep);

        let cli = Cli::try_parse_from(["wright", "doctor", "--verify", "--json"]).unwrap();
        let Commands::Inspect(InspectCommands::Doctor(args)) = cli.command else {
            panic!("expected doctor");
        };
        assert!(args.verify);
        assert!(args.json);
    }

    #[test]
    fn info_modes_parse() {
        let cli = Cli::try_parse_from(["wright", "info", "zlib"]).unwrap();
        let Commands::Inspect(InspectCommands::Info(args)) = cli.command else {
            panic!("expected info");
        };
        assert_eq!(args.targets, vec!["zlib"]);

        let cli = Cli::try_parse_from(["wright", "info", "zlib", "--files", "--json"]).unwrap();
        let Commands::Inspect(InspectCommands::Info(args)) = cli.command else {
            panic!("expected info");
        };
        assert!(args.files);
        assert!(args.json);

        let cli = Cli::try_parse_from(["wright", "info", "--history"]).unwrap();
        let Commands::Inspect(InspectCommands::Info(args)) = cli.command else {
            panic!("expected info");
        };
        assert!(args.history);
        assert!(args.targets.is_empty());

        let cli = Cli::try_parse_from(["wright", "info", "zlib", "--deps", "--tree"]).unwrap();
        let Commands::Inspect(InspectCommands::Info(args)) = cli.command else {
            panic!("expected info");
        };
        assert!(args.deps.is_some());
        assert!(args.tree);
    }

    #[test]
    fn install_upgrade_launch_image_and_build_parse() {
        let cli = Cli::try_parse_from(["wright", "install", "zlib", "--fresh", "--yes"]).unwrap();
        let Commands::System(SystemCommands::Install(args)) = cli.command else {
            panic!("expected install");
        };
        assert!(args.fresh);
        assert!(args.yes);

        let cli = Cli::try_parse_from(["wright", "upgrade", "all", "--no-cache", "--yes"]).unwrap();
        let Commands::System(SystemCommands::Upgrade(args)) = cli.command else {
            panic!("expected upgrade");
        };
        assert!(args.no_cache);
        assert!(args.yes);

        let cli =
            Cli::try_parse_from(["wright", "launch", "--root", "/mnt/new", "--no-cache"]).unwrap();
        assert_eq!(cli.root, Some(PathBuf::from("/mnt/new")));
        let Commands::System(SystemCommands::Launch(args)) = cli.command else {
            panic!("expected launch");
        };
        assert!(args.no_cache);

        let cli = Cli::try_parse_from([
            "wright",
            "image",
            "--root",
            "/mnt/staging",
            "--output",
            "rescue.iso",
            "--format",
            "iso",
            "--label",
            "RESCUE",
        ])
        .unwrap();
        assert_eq!(cli.root, Some(PathBuf::from("/mnt/staging")));
        let Commands::Local(LocalCommands::Image(args)) = cli.command else {
            panic!("expected image");
        };
        assert_eq!(args.label, "RESCUE");
        assert_eq!(args.format, crate::cli::image::ImageFormatArg::Iso);

        let cli =
            Cli::try_parse_from(["wright", "build", "zlib", "--no-cache", "--dry-run"]).unwrap();
        let Commands::Local(LocalCommands::Build(args)) = cli.command else {
            panic!("expected build");
        };
        assert!(args.no_cache);
        assert!(args.dry_run);
    }
}
