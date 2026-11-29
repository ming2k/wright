//! `wright launch` — fill an empty target root with a coherent Wright system.
//!
//! Launch is the bootstrap pipeline: validate the target, resolve folio
//! references, sync plan/folio/executor sources into the target, redirect all
//! build artefacts and the registry into the target, register external
//! assumptions, drive the install pipeline wave by wave, run post-launch and
//! finalize hooks, enforce optional closed-world semantics, verify the boot
//! contract, and write the system manifest.
//!
//! Re-running launch against the same root **converges drift** — unchanged
//! plans are skipped, missing ones are built, changed ones are rebuilt, and
//! completed hooks are skipped until their script or system identity changes.

use std::collections::HashSet;
use std::ffi::{CString, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use sha2::{Digest, Sha256};
use tracing::{debug, info};
use wright_registry::database::{InstalledDb, Origin, ReadOnlyDb};

use crate::config::GlobalConfig;
use crate::error::{Result, WrightError};
use crate::operations::install::{InstallRequest, execute_install};
use crate::operations::remove::execute_remove;
use crate::resolve::{BuildPlanOptions, DepDomain, create_execution_plan};
use wright_part::folio::{
    self, BootManifest, Expansion, FolioManifest, FolioProvide, Hook, HookStage,
};
use wright_part::system::{SYSTEM_MANIFEST_FORMAT, SystemManifest, SystemPlan};

/// A single user request to launch a folio or set of plans into `root`.
pub struct LaunchRequest {
    pub source: LaunchSource,
    pub dry_run: bool,
    pub force: bool,
    /// Wipe forge workspaces before building; `force` implies it.
    pub fresh: bool,
    /// Cold build: purge the target root's caches and deny all derived reuse.
    pub no_cache: bool,
    /// Permit a plain directory that is not a mount point. Required for image
    /// staging and tests; a real machine should be mounted first.
    pub allow_directory: bool,
    /// Permit a non-empty directory that is not already a Wright target.
    pub allow_nonempty: bool,
    /// Minimum free space required before work starts, in MiB. Zero disables.
    pub min_free_mib: u64,
    /// Refuse to finish if the target contains deployed plans outside the
    /// resolved folio closure.
    pub exact: bool,
    /// Remove deployed plans outside the resolved folio closure. Implies
    /// exactness after the removals.
    pub prune: bool,
}

/// Where the launch's plan list comes from.
pub enum LaunchSource {
    /// Direct path to a single `folio.toml`.
    Folio(PathBuf),
    /// Mix of plan names and `@folio` references, with an optional plan
    /// repository root searched first (its `folios/` included).
    Targets {
        plans_dir: Option<PathBuf>,
        targets: Vec<String>,
    },
}

/// Resolved launch plan after folio expansion.  Contains everything the
/// later stages need without further filesystem lookup.
struct LaunchPlan {
    label: String,
    manifest_name: String,
    manifest_version: String,
    targets: Vec<String>,
    provides: Vec<FolioProvide>,
    hooks: Vec<Hook>,
    /// Optional boot contract that must hold inside the target after hooks.
    boot: Option<BootManifest>,
    /// `--folio FILE` as `(declared name, path)`: mirrored into the target
    /// repository's `folios/`, overriding a repository folio of that name.
    launched_folio: Option<(String, PathBuf)>,
    /// Plan source directories to mirror into the target root.
    plans_dirs: Vec<PathBuf>,
}

// ── Entry point ────────────────────────────────────────────────────────

pub async fn execute_launch(
    request: LaunchRequest,
    config: &GlobalConfig,
    db_path: &Path,
    root_dir: &Path,
    verbose: u8,
    quiet: bool,
) -> Result<()> {
    if root_dir == Path::new("/") {
        return Err(forge_err(
            "wright launch refuses to fill `/`; pass --root <PATH> pointing at a mounted target root",
        ));
    }

    let plan = resolve_launch_plan(&request.source, config)?;
    if let Some(boot) = &plan.boot
        && boot.required_entries().is_empty()
    {
        return Err(forge_err(
            "[boot] declares no kernel, initramfs, bootloader, or required_paths",
        ));
    }
    let mut launch_config = config.rooted_for_launch(root_dir);
    // `--db` overrides the derived registry path. Deployment and resolution
    // must agree on this path even when the caller supplied an explicit one.
    launch_config.general.db_path = db_path.to_path_buf();
    // Build from exactly the roots the launch resolved: `--plans` first,
    // then the configured ones. Resolution, folios, and the target mirror
    // must all see the same repositories.
    if let Some((primary, extra)) = plan.plans_dirs.split_first() {
        launch_config.general.plans_dir = primary.clone();
        launch_config.general.extra_plans_dirs = extra.to_vec();
    }

    if request.dry_run {
        print_dry_run(
            &plan,
            root_dir,
            request.exact || request.prune,
            request.prune,
        );
        if request.no_cache {
            let purge = crate::operations::cache_purge::plan(
                &launch_config,
                db_path,
                &[],
                &launch_config.general.parts_dir,
            )?;
            crate::cli_action!(
                "Dry-run",
                "would purge {} (upper bound; verified pinned inputs may be retained)",
                crate::operations::cache_purge::summary(&purge)
            );
        }
        return Ok(());
    }

    prepare_target_root(root_dir, &request)
        .map_err(|e| forge_err(format!("prepare target root {}: {}", root_dir.display(), e)))?;
    // `launch` mutates a target root; serialize against installs and, when it
    // purges caches, against ordinary builds. Lock order: wright → build.
    let _wright_lock = wright_lock::acquire_lock(
        &wright_lock::lock_dir_from_db(db_path),
        wright_lock::LockIdentity::Command("wright"),
        wright_lock::LockMode::Exclusive,
    )
    .map_err(|e| WrightError::context("failed to start launch", e))?;
    let _build_lock = if request.no_cache {
        Some(
            wright_lock::acquire_lock(
                &wright_lock::lock_dir_from_db(db_path),
                wright_lock::LockIdentity::Command("build"),
                wright_lock::LockMode::Exclusive,
            )
            .map_err(|e| WrightError::context("failed to acquire cold-launch cache lock", e))?,
        )
    } else {
        None
    };

    clear_system_metadata(root_dir)?;

    // Recover interrupted delivery/removal state now that the target is known
    // to be valid and the command lock is held. The CLI deliberately leaves
    // this to launch instead of opening the registry during dispatch, where an
    // invalid target would already have been mutated.
    {
        let db = InstalledDb::open(
            db_path,
            Some(&crate::ledger::dir(&launch_config, Some(db_path))),
        )
        .await
        .map_err(|e| WrightError::context("open target database for recovery", e))?;
        wright_registry::delivery::recover_if_needed(&db).await?;
        crate::transaction::recover_transactions(root_dir, &db).await?;
    }

    sync_sources(&plan, &launch_config, root_dir)?;
    write_target_wright_toml(root_dir, &launch_config)?;
    register_provides(&launch_config, db_path, &plan.provides).await?;

    let part_store = crate::resolve::setup_part_store(&launch_config)?;
    execute_install(InstallRequest {
        build_opts: None,
        targets: plan.targets.clone(),
        deps: DepDomain::empty(),
        rdeps: DepDomain::empty(),
        match_policies: Vec::new(),
        dep_match_policies: None,
        deps_depth: None,
        rdeps_depth: None,
        force: request.force,
        clean: request.force || request.fresh,
        no_cache: request.no_cache,
        config: &launch_config,
        db_path,
        root_dir,
        verbose,
        quiet,
        part_store: &part_store,
        run_hooks: false,
        dry_run: false,
        assume_yes: true,
        resolved_build_set: None,
        inhibit_rebuild: false,
        reject_outdated_targets: false,
    })
    .await?;

    let hook_system = hook_system_id(db_path, &plan).await?;
    run_hooks(root_dir, &plan.hooks, request.force, &hook_system).await?;
    enforce_closed_world(
        root_dir,
        db_path,
        &launch_config,
        &plan,
        request.exact || request.prune,
        request.prune,
    )
    .await?;
    verify_boot_contract(root_dir, plan.boot.as_ref())?;
    write_boot_contract(root_dir, plan.boot.as_ref())?;
    write_system_manifest(root_dir, db_path, &launch_config, &plan).await?;

    if !root_dir.join("usr/bin/wright").is_file() {
        crate::cli_warn!(
            "target has no /usr/bin/wright; it can be maintained from the host but cannot self-maintain"
        );
    }

    crate::cli_output!("launched {} -> {}", plan.label, root_dir.display());
    Ok(())
}

// ── Plan resolution ────────────────────────────────────────────────────

fn resolve_launch_plan(source: &LaunchSource, config: &GlobalConfig) -> Result<LaunchPlan> {
    match source {
        LaunchSource::Folio(path) => {
            let manifest = FolioManifest::load(path)?;
            if !folio::is_valid_name(&manifest.folio.name) {
                return Err(forge_err(format!(
                    "{}: invalid folio name '{}': must match [a-z0-9][a-z0-9._+-]*",
                    path.display(),
                    manifest.folio.name
                )));
            }
            let plans_dirs = host_plans_dirs(config, None);
            Ok(LaunchPlan {
                label: format!("folio {} {}", manifest.folio.name, manifest.folio.version),
                launched_folio: Some((manifest.folio.name.clone(), path.clone())),
                manifest_name: manifest.folio.name,
                manifest_version: manifest.folio.version,
                targets: manifest.folio.plans,
                provides: manifest.provides,
                hooks: manifest.hooks,
                boot: manifest.boot,
                plans_dirs,
            })
        }
        LaunchSource::Targets { plans_dir, targets } => {
            if targets.is_empty() {
                return Err(forge_err(
                    "wright launch needs --folio or one or more targets; nothing to do",
                ));
            }
            let plans_dirs = host_plans_dirs(config, plans_dir.as_deref());
            let folio_dirs = wright_plan::repo::folio_dirs(&plans_dirs);
            let expansion: Expansion = folio::expand(targets, &folio_dirs)?;
            if expansion.plans.is_empty() {
                return Err(forge_err("no plans to forge after expanding folios"));
            }
            Ok(LaunchPlan {
                label: "plans".into(),
                manifest_name: "plans".into(),
                manifest_version: "1".into(),
                targets: expansion.plans,
                provides: expansion.provides,
                hooks: expansion.hooks,
                boot: expansion.boot,
                launched_folio: None,
                plans_dirs,
            })
        }
    }
}

/// Plan source directories on the host, in priority order, deduplicated.
fn host_plans_dirs(config: &GlobalConfig, override_: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(o) = override_ {
        dirs.push(o.to_path_buf());
    }
    dirs.push(config.general.plans_dir.clone());
    dirs.extend(config.general.extra_plans_dirs.iter().cloned());
    dedup(dirs)
}

fn dedup(v: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = std::collections::HashSet::new();
    v.into_iter().filter(|p| seen.insert(p.clone())).collect()
}

// ── Dry run ────────────────────────────────────────────────────────────

fn print_dry_run(plan: &LaunchPlan, root_dir: &Path, exact: bool, prune: bool) {
    crate::cli_output!("[dry-run] {} -> {}", plan.label, root_dir.display());
    crate::cli_output!(
        "[dry-run] would forge and deploy {} plan(s):",
        plan.targets.len()
    );
    for t in &plan.targets {
        crate::cli_output!("  {t}");
    }
    if !plan.provides.is_empty() {
        crate::cli_output!(
            "[dry-run] would assume {} external(s):",
            plan.provides.len()
        );
        for p in &plan.provides {
            crate::cli_output!("  {} {}", p.name, p.version);
        }
    }
    if !plan.hooks.is_empty() {
        let post = plan
            .hooks
            .iter()
            .filter(|hook| hook.stage == HookStage::PostLaunch)
            .count();
        let finalize = plan.hooks.len() - post;
        crate::cli_output!(
            "[dry-run] would run {post} post-launch and {finalize} finalize hook(s)"
        );
    }
    if plan.boot.is_some() {
        crate::cli_output!("[dry-run] boot contract would be verified after hooks");
    }
    if exact {
        crate::cli_output!("[dry-run] deployed plans outside the folio closure would be rejected");
    }
    if prune {
        crate::cli_output!("[dry-run] deployed plans outside the folio closure would be removed");
    }
}

// ── Side effects ───────────────────────────────────────────────────────

/// Create the directory layout the target needs before any artefact lands.
fn prepare_target_root(root_dir: &Path, request: &LaunchRequest) -> io::Result<()> {
    if !root_dir.exists() {
        if !request.allow_directory {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "target root does not exist; mount the target first, or pass --allow-directory for image staging",
            ));
        }
        fs::create_dir_all(root_dir)?;
    }
    if !root_dir.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "target root is not a directory",
        ));
    }

    let canonical = root_dir.canonicalize()?;
    if canonical == Path::new("/") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "target root resolves to `/`; refusing to overwrite the live system",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let target = fs::metadata(root_dir)?;
        let live = fs::metadata("/")?;
        if target.dev() == live.dev() && target.ino() == live.ino() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "target root is a bind mount of `/`; refusing to overwrite the live system",
            ));
        }
    }

    if !request.allow_directory && !is_mount_point(root_dir)? {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "target root is not a mount point; mount the target first, or pass --allow-directory for image staging",
        ));
    }

    let is_empty = is_effectively_empty(root_dir)?;
    if !is_empty && !request.allow_nonempty && !is_wright_target(root_dir) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "target root is not empty and is not a Wright target; pass --allow-nonempty to overwrite it",
        ));
    }

    ensure_free_space(root_dir, request.min_free_mib)?;
    ensure_target_skeleton(root_dir)
}

/// A target is a Wright target if it carries the bootstrap marker that launch
/// writes before it starts deploying. This is what makes re-running launch on
/// a populated target a convergence operation instead of an overwrite.
/// A freshly formatted ext4 filesystem contains `lost+found`; that is not user
/// data and must not force `--allow-nonempty` on every normal mount.
fn is_effectively_empty(root_dir: &Path) -> io::Result<bool> {
    for entry in fs::read_dir(root_dir)? {
        let entry = entry?;
        if entry.file_name() != "lost+found" {
            return Ok(false);
        }
    }
    Ok(true)
}

fn is_wright_target(root_dir: &Path) -> bool {
    root_dir.join("etc/wright/wright.toml").is_file()
        || root_dir.join("var/lib/wright/wright.db").is_file()
}

#[cfg(target_os = "linux")]
fn is_mount_point(path: &Path) -> io::Result<bool> {
    let canonical = path.canonicalize()?;
    let Ok(mountinfo) = fs::read_to_string("/proc/self/mountinfo") else {
        return is_separate_device(path);
    };
    for line in mountinfo.lines() {
        let Some(mount) = line.split_whitespace().nth(4) else {
            continue;
        };
        if Path::new(&unescape_mountinfo(mount)) == canonical {
            return Ok(true);
        }
    }
    // A bind mount of the same filesystem may still be absent from a
    // constrained /proc; fall back to the device comparison.
    is_separate_device(path)
}

#[cfg(not(target_os = "linux"))]
fn is_mount_point(path: &Path) -> io::Result<bool> {
    is_separate_device(path)
}

#[cfg(unix)]
fn is_separate_device(path: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::metadata(path)?;
    let Some(parent) = path.parent() else {
        return Ok(false);
    };
    let parent = fs::metadata(parent)?;
    Ok(meta.dev() != parent.dev())
}

#[cfg(not(unix))]
fn is_separate_device(_path: &Path) -> io::Result<bool> {
    Ok(false)
}

#[cfg(target_os = "linux")]
fn unescape_mountinfo(value: &str) -> String {
    value
        .replace(r"\040", " ")
        .replace(r"\011", "\t")
        .replace(r"\012", "\n")
        .replace(r"\134", "\\")
}

fn ensure_free_space(root_dir: &Path, min_free_mib: u64) -> io::Result<()> {
    if min_free_mib == 0 {
        return Ok(());
    }
    let stats = nix::sys::statvfs::statvfs(root_dir)
        .map_err(|e| io::Error::other(format!("statvfs {}: {e}", root_dir.display())))?;
    let available = u128::from(stats.blocks_available()) * u128::from(stats.fragment_size());
    let required = u128::from(min_free_mib) * 1024 * 1024;
    if available < required {
        return Err(io::Error::other(format!(
            "target root has {} MiB free; at least {} MiB is required",
            available / (1024 * 1024),
            min_free_mib
        )));
    }
    Ok(())
}

fn ensure_target_skeleton(root_dir: &Path) -> io::Result<()> {
    for sub in [
        "var/lib/wright",
        "var/lib/wright/parts",
        "var/lib/wright/store",
        "var/lib/wright/staging",
        "var/lib/wright/locks",
        "var/lib/wright/repo",
        "var/lib/wright/sources",
        "var/lib/wright/ledger",
        "var/log/wright",
        "var/tmp/wright",
        "var/tmp/wright/workshop",
        "etc/wright",
        "etc/wright/executors",
    ] {
        let p = root_dir.join(sub);
        std::fs::create_dir_all(&p)?;
        if sub.starts_with("var/log") || sub.starts_with("var/tmp") {
            crate::util::fs::ensure_public_tree(&p, Some(root_dir)).ok();
        }
    }
    Ok(())
}

/// Plan repository of a launched system, relative to its root.
const TARGET_REPO: &str = "var/lib/wright/repo";

/// Mirror the host plan repositories into the target so the deployed system
/// can self-maintain without referring back to the host.
fn sync_sources(plan: &LaunchPlan, config: &GlobalConfig, root_dir: &Path) -> Result<()> {
    // `plans_dirs` is every host root in precedence order (`--plans`, then
    // `plans_dir`, then `extra_plans_dirs`): the first root wins.
    let index = wright_plan::PlanIndex::discover(&plan.plans_dirs)?;
    let launched = plan
        .launched_folio
        .as_ref()
        .map(|(name, path)| (name.as_str(), path.as_path()));
    sync_plan_repo(&index, launched, &root_dir.join(TARGET_REPO))?;
    sync_executors(
        &config.general.executors_dir,
        &root_dir.join("etc/wright/executors"),
    )?;
    Ok(())
}

/// Mirror the host executor directory into the target. A launched system is
/// self-contained; a target `wright.toml` that points at an empty executors
/// directory would silently change how plans build.
fn sync_executors(source: &Path, target: &Path) -> Result<()> {
    if !source.is_dir() {
        std::fs::create_dir_all(target).map_err(forge_io)?;
        return Ok(());
    }
    mirror_dir(source, target).map_err(forge_io)?;
    Ok(())
}

/// Make `target_repo` a `sharded-v1` mirror of every active host plan
/// (ADR-0066): `plans/<shard>/<name>/` per plan, whatever the host layout,
/// plus a `repo.toml` carrying the primary repository's name and tier policy,
/// and `folios/` holding every active folio plus `launched` (ADR-0067).
/// Shadowed host copies are never mirrored.
fn sync_plan_repo(
    index: &wright_plan::PlanIndex,
    launched: Option<(&str, &Path)>,
    target_repo: &Path,
) -> Result<()> {
    use wright_plan::repo::{
        FOLIOS_DIR, REPO_FILE, RepoConfig, RepoLayout, SHARDED_PLANS_DIR, shard_for,
    };

    let target_plans = target_repo.join(SHARDED_PLANS_DIR);
    std::fs::create_dir_all(&target_plans).map_err(forge_io)?;

    let descriptor = RepoConfig {
        layout: RepoLayout::ShardedV1,
        ..index
            .roots()
            .first()
            .and_then(|root| root.repo.clone())
            .unwrap_or_else(|| RepoConfig {
                name: "local".to_string(),
                layout: RepoLayout::ShardedV1,
                tiers: Default::default(),
            })
    };
    std::fs::write(target_repo.join(REPO_FILE), descriptor.to_toml()).map_err(forge_io)?;

    let catalog = index.catalog()?;
    let mut keep: HashSet<PathBuf> = HashSet::new();
    let mut totals = SyncStats::default();
    for entry in catalog.entries() {
        let Some(source) = entry.path.parent() else {
            continue;
        };
        let rel = Path::new(shard_for(&entry.name)).join(&entry.name);
        let stats = mirror_dir(source, &target_plans.join(&rel))
            .map_err(|e| forge_err(format!("sync plan {}: {}", entry.name, e)))?;
        debug!(
            event = "launch.plan_synced",
            plan = %entry.name,
            copied = stats.copied,
            removed = stats.removed,
            "plan synced"
        );
        totals.add(&stats);
        keep.insert(rel);
    }
    prune_target_plans(&target_plans, &keep)?;
    info!(
        event = "launch.plans_synced",
        plans = keep.len(),
        copied = totals.copied,
        removed = totals.removed,
        "plan sources synced"
    );

    let mut folios: std::collections::BTreeMap<&str, &Path> = catalog
        .folios()
        .map(|f| (f.name.as_str(), f.path.as_path()))
        .collect();
    if let Some((name, path)) = launched {
        folios.insert(name, path);
    }
    sync_target_folios(&folios, &target_repo.join(FOLIOS_DIR))
}

/// Make `target` hold exactly `<name>.toml` for each folio.
fn sync_target_folios(
    folios: &std::collections::BTreeMap<&str, &Path>,
    target: &Path,
) -> Result<()> {
    std::fs::create_dir_all(target).map_err(forge_io)?;
    let mut wanted: HashSet<OsString> = HashSet::new();
    let mut copied = 0;
    for (name, source) in folios {
        let file = OsString::from(format!("{name}.toml"));
        let dest = target.join(&file);
        if needs_copy(source, &dest) {
            std::fs::copy(source, &dest).map_err(forge_io)?;
            copied += 1;
        }
        wanted.insert(file);
    }
    for entry in std::fs::read_dir(target).map_err(forge_io)? {
        let entry = entry.map_err(forge_io)?;
        if wanted.contains(&entry.file_name()) {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            std::fs::remove_dir_all(&path).map_err(forge_io)?;
        } else {
            std::fs::remove_file(&path).map_err(forge_io)?;
        }
    }
    info!(
        event = "launch.folios_synced",
        total = folios.len(),
        copied,
        "folios synced"
    );
    Ok(())
}

/// Remove target `<shard>/<name>` directories with no active host plan, and
/// shards left empty. The target plan tree is a mirror, not an accumulation.
fn prune_target_plans(target_plans: &Path, keep: &HashSet<PathBuf>) -> Result<()> {
    for shard in std::fs::read_dir(target_plans).map_err(forge_io)? {
        let shard = shard.map_err(forge_io)?;
        let shard_path = shard.path();
        if !shard_path.is_dir() {
            std::fs::remove_file(&shard_path).map_err(forge_io)?;
            continue;
        }
        for plan in std::fs::read_dir(&shard_path).map_err(forge_io)? {
            let plan = plan.map_err(forge_io)?;
            let rel = Path::new(&shard.file_name()).join(plan.file_name());
            if keep.contains(&rel) {
                continue;
            }
            let path = plan.path();
            if path.is_dir() {
                std::fs::remove_dir_all(&path).map_err(forge_io)?;
            } else {
                std::fs::remove_file(&path).map_err(forge_io)?;
            }
            info!(
                event = "launch.plan_removed",
                plan = %plan.file_name().to_string_lossy(),
                "stale plan source removed"
            );
        }
        if std::fs::read_dir(&shard_path)
            .map_err(forge_io)?
            .next()
            .is_none()
        {
            std::fs::remove_dir(&shard_path).map_err(forge_io)?;
        }
    }
    Ok(())
}

#[derive(Default)]
struct SyncStats {
    copied: usize,
    removed: usize,
}

impl SyncStats {
    fn add(&mut self, other: &Self) {
        self.copied += other.copied;
        self.removed += other.removed;
    }
}

/// Recursively make `dst` a mirror of `src`: copy changed files, prune
/// entries that no longer exist in `src`.
fn mirror_dir(src: &Path, dst: &Path) -> std::io::Result<SyncStats> {
    std::fs::create_dir_all(dst)?;
    let mut stats = SyncStats::default();

    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let s = entry.path();
        let name = entry.file_name();
        let d = dst.join(&name);
        if s.is_dir() {
            let sub = mirror_dir(&s, &d)?;
            stats.copied += sub.copied;
            stats.removed += sub.removed;
        } else if needs_copy(&s, &d) {
            std::fs::copy(&s, &d)?;
            stats.copied += 1;
        }
    }

    for entry in std::fs::read_dir(dst)? {
        let entry = entry?;
        let d = entry.path();
        let name = entry.file_name();
        if !src.join(&name).exists() {
            if d.is_dir() {
                std::fs::remove_dir_all(&d)?;
            } else {
                std::fs::remove_file(&d)?;
            }
            stats.removed += 1;
        }
    }

    Ok(stats)
}

/// True when `dst` is absent or differs from `src`.
///
/// Size and mtime are the fast path. When both agree, the bytes are still
/// compared: a same-size edit within the filesystem's timestamp granularity
/// must not leave a stale plan in the target.
fn needs_copy(src: &Path, dst: &Path) -> bool {
    if !dst.is_file() {
        return true;
    }
    let Ok(s) = std::fs::metadata(src) else {
        return true;
    };
    let Ok(d) = std::fs::metadata(dst) else {
        return true;
    };
    if s.len() != d.len() || mtime(&s) != mtime(&d) {
        return true;
    }
    match (std::fs::read(src), std::fs::read(dst)) {
        (Ok(a), Ok(b)) => a != b,
        _ => true,
    }
}

#[cfg(unix)]
fn mtime(meta: &std::fs::Metadata) -> std::time::SystemTime {
    use std::os::unix::fs::MetadataExt;
    std::time::UNIX_EPOCH + std::time::Duration::from_secs(meta.mtime() as u64)
}

#[cfg(windows)]
fn mtime(meta: &std::fs::Metadata) -> std::time::SystemTime {
    meta.modified().unwrap_or(std::time::UNIX_EPOCH)
}

/// Enforce the folio as an exact system definition when requested.
///
/// Ordinary launch converges the listed plans and leaves anything else alone.
/// Image builds and rescue media need the stronger property: every deployed
/// plan is reachable from the folio. `prune` removes extras transactionally;
/// `exact` only reports them.
async fn enforce_closed_world(
    root_dir: &Path,
    db_path: &Path,
    config: &GlobalConfig,
    plan: &LaunchPlan,
    check: bool,
    prune: bool,
) -> Result<()> {
    if !check {
        return Ok(());
    }

    // Build the expected closure from the plan graph, not from whatever the
    // previous target state happened to contain. `fetch_only` avoids injecting
    // bootstrap tasks that are build mechanics, not installed plans.
    let expected = create_execution_plan(
        config,
        plan.targets.clone(),
        &BuildPlanOptions {
            fetch_only: true,
            ..Default::default()
        },
        DepDomain::ALL,
    )?
    .build_set()
    .clone();

    let provided: std::collections::HashSet<&str> = plan
        .provides
        .iter()
        .map(|provide| provide.name.as_str())
        .collect();
    let db = InstalledDb::open(db_path, Some(&crate::ledger::dir(config, Some(db_path))))
        .await
        .map_err(|e| WrightError::context("open target database for exactness check", e))?;
    let mut extras = Vec::new();
    for plan_record in db
        .list_plans()
        .await
        .map_err(|e| WrightError::context("list target plans for exactness check", e))?
    {
        let parts = db
            .get_parts_by_plan_id(plan_record.id)
            .await
            .map_err(|e| WrightError::context("list target plan outputs", e))?;
        let in_closure = expected.contains(&plan_record.name);
        let has_managed_output = parts.iter().any(|part| part.origin != Origin::External);
        let all_external = !parts.is_empty() && !has_managed_output;
        let keep_external = provided.contains(plan_record.name.as_str());
        if (has_managed_output && !in_closure) || (all_external && !in_closure && !keep_external) {
            extras.push(plan_record.name);
        }
    }
    extras.sort();
    if extras.is_empty() {
        return Ok(());
    }

    if !prune {
        return Err(forge_err(format!(
            "target contains plans outside the folio closure: {} (re-run with --prune to remove them)",
            extras.join(", ")
        )));
    }

    crate::cli_action!(
        "Pruning",
        "{} plan(s) outside the folio closure",
        extras.len()
    );
    let refs: Vec<&str> = extras.iter().map(String::as_str).collect();
    execute_remove(&db, &refs, false, false, false, false, true, root_dir).await?;
    Ok(())
}

/// Write the system-level manifest consumed by `wright image`.
///
/// This is the launch-time statement of what the target contains. The
/// registry remains authoritative; the manifest is a portable, inspectable
/// snapshot for the image builder and for operators verifying a rescue disk.
async fn write_system_manifest(
    root_dir: &Path,
    db_path: &Path,
    config: &GlobalConfig,
    plan: &LaunchPlan,
) -> Result<()> {
    let db = ReadOnlyDb::open_read_only(db_path)
        .await
        .map_err(|e| WrightError::context("open target database for system manifest", e))?;
    let mut records = db
        .list_plans()
        .await
        .map_err(|e| WrightError::context("list target plans for system manifest", e))?;
    records.sort_by(|a, b| a.name.cmp(&b.name));

    let plans = records
        .into_iter()
        .map(|record| SystemPlan {
            name: record.name,
            version: record.version,
            release: record.release,
            epoch: record.epoch,
            arch: record.arch,
            plan_checksum: record.plan_checksum,
            source_checksums: record.source_checksums.unwrap_or_default(),
        })
        .collect();

    let manifest = SystemManifest {
        format: SYSTEM_MANIFEST_FORMAT,
        name: plan.manifest_name.clone(),
        version: plan.manifest_version.clone(),
        arch: config.general.arch.clone(),
        wright_version: env!("CARGO_PKG_VERSION").to_string(),
        built_at: chrono::Utc::now().to_rfc3339(),
        plans,
        provides: plan.provides.clone(),
        boot: plan.boot.clone(),
    };
    manifest
        .save(root_dir)
        .map_err(|e| forge_err(e.to_string()))
}

/// Remove metadata from a previous launch before rebuilding it. If this run
/// fails, the target must not keep claiming the old boot contract or system
/// manifest.
fn clear_system_metadata(root_dir: &Path) -> Result<()> {
    BootManifest::remove_from_target(root_dir).map_err(|e| forge_err(e.to_string()))?;
    let manifest = SystemManifest::path(root_dir);
    if manifest.exists() {
        fs::remove_file(&manifest).map_err(forge_io)?;
    }
    Ok(())
}

/// Persist the folio's boot contract inside the target so `wright doctor
/// --root` can verify bootability long after launch. A later launch without a
/// contract removes the stale file rather than leaving a false promise.
fn write_boot_contract(root_dir: &Path, boot: Option<&BootManifest>) -> Result<()> {
    match boot {
        Some(boot) => {
            if boot.required_entries().is_empty() {
                return Err(forge_err(
                    "[boot] declares no kernel, initramfs, bootloader, or required_paths",
                ));
            }
            boot.save_to_target(root_dir)
                .map_err(|e| forge_err(e.to_string()))
        }
        None => BootManifest::remove_from_target(root_dir).map_err(|e| forge_err(e.to_string())),
    }
}

/// Fail closed when a declared boot artifact is absent. A package-manager
/// success is not a bootable-system success.
fn verify_boot_contract(root_dir: &Path, boot: Option<&BootManifest>) -> Result<()> {
    let Some(boot) = boot else {
        crate::cli_warn!("no [boot] contract declared; target bootability was not verified");
        return Ok(());
    };

    let issues = boot.verify(root_dir);
    if issues.is_empty() {
        return Ok(());
    }
    Err(forge_err(format!(
        "boot contract is not satisfied:\n  {}",
        issues.join("\n  ")
    )))
}

/// Write the deployed system's `wright.toml`.  Every path is target-local
/// so a fresh boot into the target has a working config.
fn write_target_wright_toml(root_dir: &Path, config: &GlobalConfig) -> Result<()> {
    let path = root_dir.join("etc/wright/wright.toml");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(forge_io)?;
    }

    let target_db = match config.general.db_path.strip_prefix(root_dir) {
        Ok(relative) => format!("/{}", relative.display()),
        Err(_) => {
            crate::cli_warn!(
                "target registry {} is outside the target root; the system is not self-contained",
                config.general.db_path.display()
            );
            config.general.db_path.display().to_string()
        }
    };

    let content = format!(
        r#"# Generated by `wright launch`.
[general]
arch          = "{arch}"
plans_dir     = "/var/lib/wright/repo"
parts_dir     = "/var/lib/wright/parts"
store_dir     = "/var/lib/wright/store"
source_dir    = "/var/lib/wright/sources"
db_path       = "{target_db}"
logs_dir      = "/var/log/wright"
ledger_dir    = "/var/lib/wright/ledger"
executors_dir = "/etc/wright/executors"

[build]
forge_dir         = "/var/tmp/wright/workshop"
default_isolation = "{isolation}"
"#,
        arch = config.general.arch,
        isolation = config.build.default_isolation,
        target_db = target_db,
    );
    std::fs::write(&path, content).map_err(forge_io)?;
    Ok(())
}

async fn register_provides(
    config: &GlobalConfig,
    db_path: &Path,
    provides: &[FolioProvide],
) -> Result<()> {
    if provides.is_empty() {
        return Ok(());
    }
    let db = InstalledDb::open(db_path, Some(&crate::ledger::dir(config, Some(db_path))))
        .await
        .map_err(|e| WrightError::context("open target database", e))?;
    for p in provides {
        db.provide_part(&p.name, &p.version)
            .await
            .map_err(|e| WrightError::context(format!("assume {}", p.name), e))?;
    }
    Ok(())
}

async fn run_hooks(root_dir: &Path, hooks: &[Hook], force: bool, system_id: &str) -> Result<()> {
    // Stage order is part of the contract: host orchestration first, then
    // target-context finalization. Declaration order cannot invert it.
    for stage in [HookStage::PostLaunch, HookStage::Finalize] {
        for (index, hook) in hooks
            .iter()
            .enumerate()
            .filter(|(_, hook)| hook.stage == stage)
        {
            if crate::cancellation::is_cancelled() {
                return Err(WrightError::Cancelled);
            }

            let fingerprint = hook_fingerprint(hook, system_id, index);
            if hook.once && !force && hook_marker(root_dir, stage, &fingerprint).is_file() {
                debug!(
                    event = "launch.hook_skipped",
                    stage = stage_name(stage),
                    "hook already completed for this system"
                );
                continue;
            }

            let result = match stage {
                HookStage::PostLaunch => run_host_hook(root_dir, hook).await,
                HookStage::Finalize => run_finalize_hook(root_dir, hook).await,
            };
            result?;

            if hook.once {
                write_hook_marker(root_dir, stage, &fingerprint)?;
            }
            debug!(
                event = "launch.hook_ok",
                stage = stage_name(stage),
                "hook ok"
            );
        }
    }
    Ok(())
}

fn stage_name(stage: HookStage) -> &'static str {
    match stage {
        HookStage::PostLaunch => "post-launch",
        HookStage::Finalize => "finalize",
    }
}

fn hook_marker(root_dir: &Path, stage: HookStage, fingerprint: &str) -> PathBuf {
    root_dir
        .join("var/lib/wright/hooks")
        .join(format!("{}-{fingerprint}.done", stage_name(stage)))
}

fn write_hook_marker(root_dir: &Path, stage: HookStage, fingerprint: &str) -> Result<()> {
    let path = hook_marker(root_dir, stage, fingerprint);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(forge_io)?;
    }
    fs::write(&path, b"completed\n").map_err(forge_io)?;
    Ok(())
}

fn hook_fingerprint(hook: &Hook, system_id: &str, index: usize) -> String {
    let mut hasher = Sha256::new();
    hasher.update(stage_name(hook.stage).as_bytes());
    hasher.update(b"\0");
    hasher.update(index.to_le_bytes());
    hasher.update(b"\0");
    hasher.update(hook.script.as_bytes());
    hasher.update(b"\0");
    hasher.update(hook.timeout.to_le_bytes());
    hasher.update(b"\0");
    hasher.update(system_id.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// Fingerprint the system identity: resolved plans, provides, boot contract,
/// and the installed registry. A hook reruns when any of those changes.
async fn hook_system_id(db_path: &Path, plan: &LaunchPlan) -> Result<String> {
    let mut hasher = Sha256::new();
    hasher.update(plan.manifest_name.as_bytes());
    hasher.update(b"\0");
    hasher.update(plan.manifest_version.as_bytes());
    hasher.update(b"\0");
    for target in &plan.targets {
        hasher.update(target.as_bytes());
        hasher.update(b"\0");
    }
    for provide in &plan.provides {
        hasher.update(provide.name.as_bytes());
        hasher.update(b"\0");
        hasher.update(provide.version.as_bytes());
        hasher.update(b"\0");
    }
    if let Some(boot) = &plan.boot {
        let serialized = toml::to_string_pretty(boot)
            .map_err(|e| forge_err(format!("serialize boot contract for hook identity: {e}")))?;
        hasher.update(serialized.as_bytes());
    }
    if db_path.exists() {
        let db = ReadOnlyDb::open_read_only(db_path)
            .await
            .map_err(|e| WrightError::context("open target database for hook identity", e))?;
        let mut plans = db
            .list_plans()
            .await
            .map_err(|e| WrightError::context("list target plans for hook identity", e))?;
        plans.sort_by(|a, b| a.name.cmp(&b.name));
        for plan in plans {
            hasher.update(plan.name.as_bytes());
            hasher.update(b"\0");
            hasher.update(plan.version.as_bytes());
            hasher.update(b"\0");
            hasher.update(plan.release.to_le_bytes());
            hasher.update(b"\0");
            hasher.update(plan.epoch.to_le_bytes());
            hasher.update(b"\n");
        }
    } else {
        hasher.update(b"empty");
    }
    Ok(format!("{:x}", hasher.finalize()))
}

async fn run_host_hook(root_dir: &Path, hook: &Hook) -> Result<()> {
    let mut command = tokio::process::Command::new("sh");
    command
        .arg("-c")
        .arg(&hook.script)
        .env("WRIGHT_ROOT", root_dir)
        .env("ROOT", root_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // Hooks are user scripts: restore the default SIGPIPE disposition for the
    // exec'd shell (wright itself keeps SIGPIPE ignored — see util::output).
    unsafe {
        command.pre_exec(|| {
            libc::umask(0o022);
            crate::util::output::restore_default_sigpipe();
            Ok(())
        });
    }
    run_hook_process(command, hook, "post-launch").await
}

async fn run_finalize_hook(root_dir: &Path, hook: &Hook) -> Result<()> {
    if !nix::unistd::geteuid().is_root() {
        return Err(forge_err(
            "finalize hooks require root (they chroot into the target)",
        ));
    }

    let root = root_dir.canonicalize().map_err(|e| {
        forge_err(format!(
            "cannot resolve target root {}: {e}",
            root_dir.display()
        ))
    })?;
    for sub in ["dev", "proc", "sys"] {
        fs::create_dir_all(root.join(sub)).map_err(forge_io)?;
    }

    let root_c = CString::new(root.as_os_str().as_encoded_bytes())
        .map_err(|e| forge_err(format!("target root is not a valid C string: {e}")))?;
    let slash = CString::new("/").unwrap();
    let binds: Vec<(CString, CString)> = ["dev", "proc", "sys"]
        .into_iter()
        .map(|name| {
            let source = CString::new(format!("/{name}")).unwrap();
            let target =
                CString::new(root.join(name).as_os_str().as_encoded_bytes().to_vec()).unwrap();
            (source, target)
        })
        .collect();

    let mut command = tokio::process::Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(&hook.script)
        .env("ROOT", "/")
        .env("WRIGHT_ROOT", "/")
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    unsafe {
        command.pre_exec(move || {
            use nix::mount::{MsFlags, mount};
            use nix::sched::{CloneFlags, unshare};
            use nix::unistd::{chdir, chroot};

            unshare(CloneFlags::CLONE_NEWNS).map_err(|e| io::Error::from_raw_os_error(e as i32))?;
            mount(
                None::<&std::ffi::CStr>,
                slash.as_c_str(),
                None::<&std::ffi::CStr>,
                MsFlags::MS_REC | MsFlags::MS_PRIVATE,
                None::<&std::ffi::CStr>,
            )
            .map_err(|e| io::Error::from_raw_os_error(e as i32))?;
            for (source, target) in &binds {
                mount(
                    Some(source.as_c_str()),
                    target.as_c_str(),
                    None::<&std::ffi::CStr>,
                    MsFlags::MS_BIND | MsFlags::MS_REC,
                    None::<&std::ffi::CStr>,
                )
                .map_err(|e| io::Error::from_raw_os_error(e as i32))?;
            }
            chroot(root_c.as_c_str()).map_err(|e| io::Error::from_raw_os_error(e as i32))?;
            chdir("/").map_err(|e| io::Error::from_raw_os_error(e as i32))?;
            libc::umask(0o022);
            crate::util::output::restore_default_sigpipe();
            Ok(())
        });
    }

    run_hook_process(command, hook, "finalize").await
}

async fn run_hook_process(
    mut command: tokio::process::Command,
    hook: &Hook,
    label: &str,
) -> Result<()> {
    let child = command
        .spawn()
        .map_err(|e| forge_err(format!("spawn {label} hook: {e}")))?;
    let timeout_secs = hook.timeout.max(1);
    let timeout = Duration::from_secs(timeout_secs);
    let output = match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(e)) => return Err(forge_err(format!("wait for {label} hook: {e}"))),
        Err(_) => {
            return Err(forge_err(format!(
                "{label} hook timed out after {timeout_secs}s"
            )));
        }
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };
        return Err(forge_err(format!(
            "{label} hook failed (exit {}): {}",
            output.status.code().unwrap_or(-1),
            detail
        )));
    }
    Ok(())
}

// ── Errors ─────────────────────────────────────────────────────────────

fn forge_err(msg: impl Into<String>) -> WrightError {
    WrightError::ForgeError(msg.into())
}

fn forge_io(e: std::io::Error) -> WrightError {
    WrightError::IoError(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn finalize_hooks_fail_closed_without_root() {
        if nix::unistd::geteuid().is_root() {
            return;
        }
        let hook = Hook {
            stage: HookStage::Finalize,
            script: "true".into(),
            timeout: 1,
            once: true,
        };
        let error = run_finalize_hook(Path::new("/tmp"), &hook)
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("require root"), "{error}");
    }

    #[test]
    fn free_space_floor_is_enforced() {
        let temp = tempfile::tempdir().unwrap();
        let request = LaunchRequest {
            source: LaunchSource::Targets {
                plans_dir: None,
                targets: vec!["x".into()],
            },
            dry_run: false,
            force: false,
            fresh: false,
            no_cache: false,
            allow_directory: true,
            allow_nonempty: true,
            min_free_mib: u64::MAX,
            exact: false,
            prune: false,
        };
        let error = prepare_target_root(temp.path(), &request)
            .unwrap_err()
            .to_string();
        assert!(error.contains("MiB free"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_to_root_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let link = temp.path().join("root-link");
        std::os::unix::fs::symlink("/", &link).unwrap();
        let request = LaunchRequest {
            source: LaunchSource::Targets {
                plans_dir: None,
                targets: vec!["x".into()],
            },
            dry_run: false,
            force: false,
            fresh: false,
            no_cache: false,
            allow_directory: true,
            allow_nonempty: true,
            min_free_mib: 0,
            exact: false,
            prune: false,
        };
        let error = prepare_target_root(&link, &request)
            .unwrap_err()
            .to_string();
        assert!(error.contains("resolves to `/`"), "{error}");
    }

    #[test]
    fn lost_and_found_does_not_count_as_user_content() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join("lost+found")).unwrap();
        let request = LaunchRequest {
            source: LaunchSource::Targets {
                plans_dir: None,
                targets: vec!["x".into()],
            },
            dry_run: false,
            force: false,
            fresh: false,
            no_cache: false,
            allow_directory: true,
            allow_nonempty: false,
            min_free_mib: 0,
            exact: false,
            prune: false,
        };
        prepare_target_root(temp.path(), &request).unwrap();
    }

    #[test]
    fn hook_fingerprint_distinguishes_identical_hooks() {
        let hook = Hook {
            stage: HookStage::PostLaunch,
            script: "true".into(),
            timeout: 1,
            once: true,
        };
        assert_ne!(
            hook_fingerprint(&hook, "system", 0),
            hook_fingerprint(&hook, "system", 1)
        );
        assert_eq!(
            hook_fingerprint(&hook, "system", 0),
            hook_fingerprint(&hook, "system", 0)
        );
    }

    fn write_plan(path: &Path, name: &str, marker: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            path,
            format!(
                "name = \"{name}\"\nversion = \"1.0.0\"\nrelease = 1\ndescription = \"{marker}\"\nlicense = \"MIT\"\narch = \"x86_64\"\n"
            ),
        )
        .unwrap();
    }

    #[test]
    fn plan_repo_mirror_is_sharded_precedence_ordered_and_pruned() {
        let temp = tempfile::tempdir().unwrap();
        let primary = temp.path().join("primary");
        let extra = temp.path().join("extra");
        std::fs::create_dir_all(&primary).unwrap();
        std::fs::write(
            primary.join("repo.toml"),
            "name = \"official\"\n[tiers]\ncore = [\"core\"]\n",
        )
        .unwrap();
        // Scan layout on the host, nested arbitrarily.
        write_plan(&primary.join("net/curl/plan.toml"), "curl", "primary curl");
        std::fs::write(primary.join("net/curl/fix.patch"), "patch").unwrap();
        write_plan(&extra.join("curl/plan.toml"), "curl", "shadowed curl");
        write_plan(&extra.join("zlib/plan.toml"), "zlib", "extra zlib");
        let folio = |name: &str, marker: &str| {
            format!("[folio]\nname = \"{name}\"\nversion = \"{marker}\"\n")
        };
        std::fs::create_dir_all(primary.join("folios")).unwrap();
        std::fs::create_dir_all(extra.join("folios")).unwrap();
        std::fs::write(primary.join("folios/base.toml"), folio("base", "primary")).unwrap();
        std::fs::write(extra.join("folios/base.toml"), folio("base", "shadowed")).unwrap();
        std::fs::write(extra.join("folios/desktop.toml"), folio("desktop", "repo")).unwrap();
        let launched = temp.path().join("my-desktop.toml");
        std::fs::write(&launched, folio("desktop", "launched")).unwrap();

        let target = temp.path().join("root/var/lib/wright/repo");
        let stale = target.join("plans/ol/old/plan.toml");
        write_plan(&stale, "old", "stale");
        std::fs::create_dir_all(target.join("folios")).unwrap();
        std::fs::write(target.join("folios/gone.toml"), folio("gone", "stale")).unwrap();

        let index = wright_plan::PlanIndex::discover(&[primary, extra]).unwrap();
        sync_plan_repo(&index, Some(("desktop", launched.as_path())), &target).unwrap();

        let curl = std::fs::read_to_string(target.join("plans/cu/curl/plan.toml")).unwrap();
        assert!(curl.contains("primary curl"), "first root must win");
        assert!(target.join("plans/cu/curl/fix.patch").is_file());
        assert!(target.join("plans/zl/zlib/plan.toml").is_file());
        assert!(
            !target.join("plans/ol").exists(),
            "stale plan and shard pruned"
        );

        let read = |rel: &str| std::fs::read_to_string(target.join(rel)).unwrap();
        assert!(
            read("folios/base.toml").contains("primary"),
            "first root's folio wins"
        );
        assert!(
            read("folios/desktop.toml").contains("launched"),
            "--folio overrides"
        );
        assert!(
            !target.join("folios/gone.toml").exists(),
            "stale folio pruned"
        );

        let mirrored = wright_plan::RepoConfig::load(&target).unwrap().unwrap();
        assert_eq!(mirrored.name, "official");
        assert_eq!(mirrored.layout, wright_plan::RepoLayout::ShardedV1);
        assert_eq!(mirrored.tiers["core"], ["core"]);

        let target_index = wright_plan::PlanIndex::discover(&[target]).unwrap();
        let catalog = target_index.catalog().unwrap();
        assert_eq!(catalog.names().collect::<Vec<_>>(), ["curl", "zlib"]);
        let folios: Vec<_> = catalog.folios().map(|f| f.name.as_str()).collect();
        assert_eq!(folios, ["base", "desktop"]);
        assert!(catalog.issues().is_empty());
    }
}
