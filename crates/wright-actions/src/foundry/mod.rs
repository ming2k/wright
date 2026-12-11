pub mod charge;
pub mod checkpoint;
pub mod executor;
pub mod forge;
pub mod layers;
pub mod logging;
pub mod mold;
pub mod staging_manifest;
pub mod variables;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Semaphore;
use tracing::info;

use crate::config::GlobalConfig;
use crate::error::{Result, WrightError};
use crate::foundry::charge::Charge;
use crate::foundry::executor::ExecutorRegistry;
use crate::foundry::mold::Mold;
use crate::isolation::IsolationLevel;
use wright_plan::manifest::PlanManifest;

pub use crate::foundry::charge::{ChargeResult, SourceDigest};
pub use crate::foundry::forge::{Forge, ForgeContext};
pub use crate::foundry::mold::MoldResult;

#[derive(Debug)]
pub struct FoundryResult {
    pub staging_dir: PathBuf,
    pub build_root: PathBuf,
    pub logs_dir: PathBuf,
    pub output_dirs: HashMap<String, PathBuf>,
    /// Weakest effective isolation policy across the pipeline and its hooks.
    pub isolation: IsolationLevel,
}

/// Options that control a single build invocation.
#[derive(Default)]
pub struct BuildOptions {
    pub stages: Vec<String>,
    pub force_stage: Vec<String>,
    pub until_stage: Option<String>,
    pub fetch_only: bool,
    pub skip_check: bool,
    pub force: bool,
    pub clean: bool,
    /// Cold build (ADR-0057): purge shared caches before building and forbid
    /// every reuse decision for this invocation. Distinct from `force`, which
    /// keeps the source cache.
    pub no_cache: bool,
    pub extra_env: HashMap<String, String>,
    pub verbose: bool,
    pub nproc_per_isolation: Option<u32>,
    pub configure_lock: Option<Arc<Semaphore>>,
    pub compile_lock: Option<Arc<Semaphore>>,
}

/// The foundry — the workshop where raw materials are transformed into
/// built artifacts.
///
/// The foundry is the micro-tier inside the **build** delivery step. It
/// orchestrates three subsystems, each with its own stages:
///
/// | Subsystem | Stages |
/// |-----------|--------|
/// | **Charge** | `fetch → verify → extract` |
/// | **Forge**  | `prepare → configure → compile → check → staging` |
/// | **Mold**   | `slice` |
///
/// Charge stages are built-in (no user scripts). Forge stages are user-defined
/// in `[pipeline.<stage>]`. Mold is a single built-in operation that divides
/// `staging/` into `outputs/<name>/` per `[[output]]` rules.
pub struct Foundry {
    config: GlobalConfig,
    executors: ExecutorRegistry,
    network_pool: Arc<Semaphore>,
}

impl Foundry {
    pub fn new(config: GlobalConfig) -> Self {
        let mut executors = ExecutorRegistry::new();
        if let Err(e) = executors.load_from_dir(&config.general.executors_dir) {
            tracing::warn!(
                "Failed to load executors from {}: {}",
                config.general.executors_dir.display(),
                e
            );
        }
        let network_pool = Arc::new(Semaphore::new(
            config.network.max_concurrent_downloads.max(1),
        ));
        Self {
            config,
            executors,
            network_pool,
        }
    }

    fn default_isolation(&self) -> Result<IsolationLevel> {
        self.config
            .build
            .default_isolation
            .parse::<IsolationLevel>()
            .map_err(|error| {
                WrightError::context(
                    format!(
                        "invalid build.default_isolation '{}'",
                        self.config.build.default_isolation
                    ),
                    error,
                )
            })
    }

    pub(crate) fn effective_isolation(
        &self,
        manifest: &PlanManifest,
        build_phase: Option<&str>,
    ) -> Result<IsolationLevel> {
        crate::foundry::forge::effective_manifest_isolation(
            manifest,
            build_phase,
            &self.executors,
            self.default_isolation()?,
        )
    }

    /// Resolve a plan's sources to their content address (ADR-0054).
    ///
    /// Cheap enough to call before every cache decision: reading local source
    /// files is the only filesystem work, and nothing is fetched or extracted.
    pub fn resolve_sources(
        &self,
        manifest: &PlanManifest,
        plan_dir: &Path,
    ) -> Result<SourceDigest> {
        Charge::new(&self.config, self.network_pool.clone()).resolve_sources(manifest, plan_dir)
    }

    /// The plan's build key: a content address of everything that determines
    /// the artefact.
    ///
    /// The sources contribute through their [`SourceDigest`], never through
    /// their declaration in the manifest — a plan that hashes its own text
    /// rather than its inputs is exactly the defect ADR-0054 closes.
    pub fn compute_build_key(&self, manifest: &PlanManifest, sources: &SourceDigest) -> String {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(manifest.metadata.name.as_bytes());
        hasher.update(
            manifest
                .metadata
                .version
                .as_deref()
                .unwrap_or("")
                .as_bytes(),
        );
        hasher.update(manifest.metadata.release.to_string().as_bytes());
        hasher.update(b"\n-- sources --\n");
        hasher.update(sources.as_str().as_bytes());
        let mut stage_names: Vec<_> = manifest.pipeline.keys().collect();
        stage_names.sort();
        for name in stage_names {
            if let Some(stage) = manifest.pipeline.get(name) {
                hasher.update(name.as_bytes());
                hasher.update(stage.script.as_bytes());
                hasher.update(stage.executor.as_bytes());
            }
        }
        format!("{:x}", hasher.finalize())
    }

    pub fn build_root(&self, manifest: &PlanManifest) -> Result<PathBuf> {
        let forge_dir = if self.config.build.forge_dir.is_absolute() {
            self.config.build.forge_dir.clone()
        } else {
            std::env::current_dir()
                .map_err(|e| WrightError::context("failed to get cwd", e))?
                .join(&self.config.build.forge_dir)
        };
        let ver = manifest.metadata.version.as_deref().unwrap_or("");
        if ver.is_empty() {
            Ok(forge_dir.join(format!("{}-noversion", manifest.metadata.name)))
        } else {
            Ok(forge_dir.join(format!("{}-{}", manifest.metadata.name, ver)))
        }
    }

    pub async fn clean(&self, manifest: &PlanManifest) -> Result<()> {
        let build_root = self.build_root(manifest)?;
        if tokio::fs::metadata(&build_root).await.is_ok() {
            crate::foundry::layers::force_clean_dir(&build_root).await?;
            tracing::debug!("Removed forge directory: {}", build_root.display());
        }
        Ok(())
    }

    pub async fn update_hashes(&self, manifest: &PlanManifest, manifest_path: &Path) -> Result<()> {
        let charge = Charge::new(&self.config, self.network_pool.clone());
        charge.update_hashes(manifest, manifest_path).await
    }

    pub async fn prefetch_sources(
        &self,
        manifest: &PlanManifest,
        plan_dir: &Path,
        no_cache: bool,
    ) -> Result<()> {
        let charge = Charge::with_no_cache(&self.config, self.network_pool.clone(), no_cache);
        charge.prefetch(manifest, plan_dir).await
    }

    pub async fn build(
        &self,
        manifest: &PlanManifest,
        plan_dir: &Path,
        base_root: &Path,
        opts: BuildOptions,
    ) -> Result<FoundryResult> {
        let timing = crate::util::timing::WorkflowTiming::new();
        let full = opts.stages.is_empty() && !opts.fetch_only && opts.until_stage.is_none();
        let result = self
            .build_inner(manifest, plan_dir, base_root, opts, timing.clone())
            .await;
        self.record_build_ledger(manifest, &timing, full, &result);
        result
    }

    /// Append the attempt's cost record to the plan ledger. Advisory:
    /// failures (read-only ledger for non-root builders, missing dirs) are
    /// logged and dropped — audit data must never fail a build.
    fn record_build_ledger(
        &self,
        manifest: &PlanManifest,
        timing: &crate::util::timing::WorkflowTiming,
        full: bool,
        result: &Result<FoundryResult>,
    ) {
        let summary = timing.summary();
        if summary.steps.is_empty() {
            // The attempt bailed before any work ran (argument validation);
            // a zero-work record would only add noise.
            return;
        }
        let staging_dir = self
            .build_root(manifest)
            .map(|root| root.join("staging"))
            .ok();
        let (staging_bytes, staging_files) = staging_dir
            .as_deref()
            .filter(|dir| dir.is_dir())
            .map(crate::ledger::dir_stats)
            .map(|(bytes, files)| (Some(bytes), Some(files)))
            .unwrap_or((None, None));
        let source_bytes =
            Charge::new(&self.config, self.network_pool.clone()).sources_bytes(manifest);
        let record = crate::ledger::BuildRecord {
            ts: chrono::Utc::now().to_rfc3339(),
            kind: "build",
            plan: manifest.metadata.name.clone(),
            version: manifest.metadata.version.clone().unwrap_or_default(),
            release: manifest.metadata.release,
            plan_checksum: manifest.plan_checksum.clone(),
            host: wright_part::platform::HostInfo::probe(false),
            wright_version: env!("CARGO_PKG_VERSION").to_string(),
            success: result.is_ok(),
            error: result
                .as_ref()
                .err()
                .map(|e| crate::util::diagnostic::flatten_error_causes(e)),
            full,
            duration_secs: summary.total.as_secs_f64(),
            stages: summary
                .steps
                .iter()
                .map(|s| crate::ledger::StageTiming {
                    name: s.name.clone(),
                    secs: s.elapsed.as_secs_f64(),
                    ok: s.ok,
                })
                .collect(),
            source_bytes: Some(source_bytes),
            staging_bytes,
            staging_files,
        };
        let ledger_dir = self.config.general.ledger_dir.clone();
        if let Err(e) = crate::ledger::append_build_record(&ledger_dir, &record) {
            tracing::warn!(
                event = "ledger.record_failed",
                plan_name = %manifest.metadata.name,
                error = %e,
                "could not append build record to ledger"
            );
        }
    }

    async fn build_inner(
        &self,
        manifest: &PlanManifest,
        plan_dir: &Path,
        base_root: &Path,
        opts: BuildOptions,
        timing: crate::util::timing::WorkflowTiming,
    ) -> Result<FoundryResult> {
        let build_phase = opts.extra_env.get("WRIGHT_BUILD_PHASE").map(String::as_str);
        let default_isolation = self.default_isolation()?;
        let effective_isolation = crate::foundry::forge::effective_manifest_isolation(
            manifest,
            build_phase,
            &self.executors,
            default_isolation,
        )?;

        if opts.clean {
            self.clean(manifest).await?;
        }

        let build_root = self.build_root(manifest)?;
        crate::util::fs::ensure_public_tree_async(&build_root, Some(&self.config.build.forge_dir))
            .await
            .ok();

        // Reap any stale overlay mounts left behind by a prior crash or
        // forced termination.  This prevents EBUSY when the user later
        // deletes the build root manually.
        if tokio::fs::metadata(&build_root).await.is_ok()
            && let Err(e) = crate::foundry::layers::detach_stale_mounts(&build_root).await
        {
            tracing::warn!(event = "build.stale_mount_cleanup_failed", path = %build_root.display(), error = %e, "Failed to detach stale mounts; continuing");
        }
        let staging_dir = build_root.join("staging");
        let logs_dir = build_root.join("logs");
        let output_dir = staging_dir.clone();
        let partial = !opts.stages.is_empty() || opts.fetch_only;

        if !opts.stages.is_empty() && opts.until_stage.is_some() {
            return Err(WrightError::ForgeError(
                "cannot combine --stage with --until-stage".to_string(),
            ));
        }

        if let Some(ref stage_name) = opts.until_stage {
            let order = crate::foundry::forge::stage_order_for_manifest(
                manifest,
                opts.extra_env.get("WRIGHT_BUILD_PHASE").map(|s| s.as_str()),
            );
            if !order.iter().any(|stage| stage == stage_name) {
                return Err(WrightError::ForgeError(format!(
                    "stage '{stage_name}' not found in forge order"
                )));
            }
        }

        if !opts.stages.is_empty() {
            if !build_root.join("layers").exists() {
                return Err(WrightError::ForgeError(
                    "cannot use --stage: no previous forge found (layers/ does not exist). Run a full forge first.".to_string()
                ));
            }
            ensure_clean_dir(&staging_dir).await?;
            ensure_clean_dir(&logs_dir).await?;
        } else {
            ensure_clean_dir(&staging_dir).await?;
            ensure_clean_dir(&logs_dir).await?;
        }

        // ------------------------------------------------------------------
        // 1. Charge — source preparation
        // ------------------------------------------------------------------
        let charge = Charge::with_no_cache(&self.config, self.network_pool.clone(), opts.no_cache);
        let charge_guard = timing.step("charge");
        let charge_result = charge.prepare(manifest, plan_dir, &build_root).await?;
        charge_guard.success();

        if opts.fetch_only {
            return Ok(FoundryResult {
                staging_dir,
                build_root,
                logs_dir,
                output_dirs: HashMap::new(),
                isolation: effective_isolation,
            });
        }

        if let Some(ref until) = opts.until_stage
            && (until == "fetch" || until == "verify" || until == "extract")
        {
            return Ok(FoundryResult {
                staging_dir,
                build_root,
                logs_dir,
                output_dirs: HashMap::new(),
                isolation: effective_isolation,
            });
        }

        // ------------------------------------------------------------------
        // 2. Forge — build execution
        // ------------------------------------------------------------------
        let rlimits = crate::isolation::ResourceLimits {
            memory_mb: manifest
                .options
                .memory_limit
                .or(self.config.build.memory_limit),
            cpu_time_secs: manifest
                .options
                .cpu_time_limit
                .or(self.config.build.cpu_time_limit),
            timeout_secs: manifest.options.timeout.or(self.config.build.timeout),
        };

        let available = std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(1);
        let total_cpus = if let Some(cap) = self.config.build.max_cpus {
            available.min(cap.max(1) as u32)
        } else {
            available
        };
        let cpu_count = opts
            .nproc_per_isolation
            .or(self.config.build.nproc_per_isolation)
            .unwrap_or(total_cpus);

        let target_dir = build_root.join("target");

        let mut vars = variables::standard_variables(variables::VariableContext {
            name: &manifest.metadata.name,
            version: manifest.metadata.version.as_deref().unwrap_or(""),
            release: manifest.metadata.release,
            arch: &manifest.metadata.arch,
            workdir: &target_dir.to_string_lossy(),
            part_dir: &staging_dir.to_string_lossy(),
            main_part_name: &manifest.metadata.name,
            main_part_dir: &staging_dir.to_string_lossy(),
        });

        for (k, v) in &manifest.options.env {
            vars.insert(k.clone(), v.clone());
        }
        vars.extend(opts.extra_env.iter().map(|(k, v)| (k.clone(), v.clone())));

        let mut forge = crate::foundry::forge::Forge::new(ForgeContext {
            manifest,
            source_dir: charge_result.dir,
            vars: vars.clone(),
            working_dir: &build_root,
            logs_dir: &logs_dir,
            base_root: base_root.to_path_buf(),
            work_dir: build_root.clone(),
            output_dir: output_dir.clone(),
            stages: opts.stages,
            force_stage: opts.force_stage,
            stop_after_stage: opts.until_stage,
            skip_check: opts.skip_check,
            force: opts.force,
            no_cache: opts.no_cache,
            executors: &self.executors,
            default_isolation,
            rlimits: rlimits.clone(),
            verbose: opts.verbose,
            cpu_count: Some(cpu_count),
            configure_lock: opts.configure_lock,
            compile_cpu_count: Some(total_cpus),
            compile_lock: opts.compile_lock,
            source_digest: charge_result.digest,
            timing: timing.clone(),
        })?;

        let plan_name = &manifest.metadata.name;
        crate::util::progress::deck_start_node(
            plan_name,
            wright_model::pipeline::PipelineNode::Build,
        );
        info!(
            verb = "Building",
            event = "build.started",
            plan_name = %plan_name,
            "{}",
            plan_name,
        );
        if let Err(e) = forge.run().await {
            info!(
                event = "build.failed",
                plan_name = %plan_name,
                error = %crate::util::diagnostic::flatten_error_causes(&e),
                "Forge failed"
            );
            return Err(e);
        }
        info!(
            event = "build.completed",
            plan_name = %plan_name,
            "build completed"
        );

        // Fail fast on an empty staging tree.  A successful forge that produces
        // zero output almost always means a stale checkpoint, a broken install
        // stage, or output corruption — shipping it would publish a part that
        // deploys nothing.  Only enforce this for full (non-partial) builds
        // that are expected to reach staging; partial runs (--stage /
        // --fetch-only) bail out earlier and never get here.
        if !partial && !dir_is_populated(&staging_dir) {
            return Err(WrightError::ForgeError(format!(
                "forge completed but staging tree {} contains no files \
                 (stale checkpoint, broken install stage, or output corruption — \
                 re-run with --force --clean)",
                staging_dir.display()
            )));
        }

        // ------------------------------------------------------------------
        // 3. Mold — output slicing
        // ------------------------------------------------------------------
        let mold_result = if !partial {
            let mold_guard = timing.step("slice");
            let result = Mold::slice(manifest, &build_root).await?;
            mold_guard.success();
            result
        } else {
            MoldResult {
                default_dir: build_root.join("outputs").join("default"),
                split_dirs: HashMap::new(),
            }
        };

        crate::util::progress::deck_finish_node(
            plan_name,
            wright_model::pipeline::PipelineNode::Build,
        );

        Ok(FoundryResult {
            staging_dir,
            build_root,
            logs_dir,
            output_dirs: mold_result.split_dirs,
            isolation: effective_isolation,
        })
    }

    /// Predict the start-to-end [`wright_model::pipeline::ExecutionRange`] for
    /// a plan before execution (ADR-0068), using the exact same CAS and
    /// hash-chain checkpoint predicates that the executor relies on.
    #[allow(clippy::too_many_arguments)]
    pub fn predict_execution_range(
        &self,
        manifest: &PlanManifest,
        plan_dir: &Path,
        is_cas_hit: bool,
        force: bool,
        clean: bool,
        no_cache: bool,
        end_step: &str,
    ) -> wright_model::pipeline::ExecutionRange {
        use wright_model::pipeline::ExecutionRange;

        if is_cas_hit && !force && !no_cache && end_step == "deploy" {
            return ExecutionRange::deploy_only();
        }
        if force || clean || no_cache {
            return if end_step == "fetch" {
                ExecutionRange::single("fetch")
            } else {
                ExecutionRange::span("fetch", end_step)
            };
        }

        let Ok(digest) = self.resolve_sources(manifest, plan_dir) else {
            return ExecutionRange::span("fetch", end_step);
        };
        if digest.is_volatile() {
            return ExecutionRange::span("fetch", end_step);
        }

        let Ok(build_root) = self.build_root(manifest) else {
            return ExecutionRange::span("fetch", end_step);
        };
        if !build_root.join(".wright-checkpoint.json").exists() {
            return ExecutionRange::span("fetch", end_step);
        }

        let version = manifest.metadata.version.as_deref().unwrap_or("");
        let Ok(cp) = crate::foundry::checkpoint::Checkpoint::load(
            build_root.clone(),
            &manifest.metadata.name,
            version,
            digest.as_str(),
        ) else {
            return ExecutionRange::span("fetch", end_step);
        };
        if cp.recorded_source_digest() != digest.as_str() {
            return ExecutionRange::span("fetch", end_step);
        }

        let Ok(default_isolation) = self.default_isolation() else {
            return ExecutionRange::span("fetch", end_step);
        };
        let target_dir = build_root.join("target");
        let staging_dir = build_root.join("staging");
        let mut vars = variables::standard_variables(variables::VariableContext {
            name: &manifest.metadata.name,
            version,
            release: manifest.metadata.release,
            arch: &manifest.metadata.arch,
            workdir: &target_dir.to_string_lossy(),
            part_dir: &staging_dir.to_string_lossy(),
            main_part_name: &manifest.metadata.name,
            main_part_dir: &staging_dir.to_string_lossy(),
        });
        for (k, v) in &manifest.options.env {
            vars.insert(k.clone(), v.clone());
        }
        vars.insert("WRIGHT_BUILD_PHASE".to_string(), "full".to_string());

        let stage_order = crate::foundry::forge::stage_order_for_manifest(manifest, Some("full"));
        let active_stages: Vec<String> = stage_order
            .into_iter()
            .filter(|s| manifest.pipeline.contains_key(s))
            .collect();
        if active_stages.is_empty() {
            return ExecutionRange::span("fetch", end_step);
        }

        let Ok(expected) = crate::foundry::forge::compute_expected_hashes(
            manifest,
            &active_stages,
            &vars,
            Some("full"),
            &self.executors,
            default_isolation,
            digest.as_str(),
        ) else {
            return ExecutionRange::span("fetch", end_step);
        };

        match cp.find_rewind_point(&active_stages, &expected) {
            None => {
                if end_step == "deploy" {
                    ExecutionRange::span("seal", "deploy")
                } else {
                    ExecutionRange::single(end_step)
                }
            }
            Some(0) => ExecutionRange::span("fetch", end_step),
            Some(idx) => ExecutionRange::span(active_stages[idx].clone(), end_step),
        }
    }
}

use std::collections::HashMap;

async fn ensure_clean_dir(dir: &Path) -> Result<()> {
    if tokio::fs::metadata(dir).await.is_ok() {
        match tokio::fs::remove_dir_all(dir).await {
            Ok(()) => {}
            Err(e) if e.raw_os_error() == Some(libc::EBUSY) => {
                let _ = nix::mount::umount2(&dir.join("target"), nix::mount::MntFlags::MNT_DETACH);
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                if let Err(e2) = tokio::fs::remove_dir_all(dir).await {
                    // A directory we cannot clean (root-owned leftovers, stale
                    // mounts) would silently poison the next build.  Fail
                    // loudly so the user knows to intervene rather than
                    // shipping a partial or empty result.
                    return Err(WrightError::ForgeError(format!(
                        "could not clean {} (busy after retry): {e2} \
                         (stale overlayfs or root-owned leftovers — re-run with --clean or as root)",
                        dir.display()
                    )));
                }
            }
            Err(e) => {
                return Err(WrightError::ForgeError(format!(
                    "could not clean {}: {e} \
                     (root-owned leftovers or permission denied — re-run with --clean or as root)",
                    dir.display()
                )));
            }
        }
    }
    tokio::fs::create_dir_all(dir).await.map_err(|e| {
        WrightError::context(
            format!("failed to create forge directory {}", dir.display()),
            e,
        )
    })?;
    crate::util::fs::ensure_public_dir_async(dir).await.ok();
    Ok(())
}

fn dir_is_populated(dir: &Path) -> bool {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                return true;
            }
            if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) && dir_is_populated(&p) {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local_manifest(path: &str) -> PlanManifest {
        PlanManifest::parse(&format!(
            r#"
name = "demo"
version = "1.0.0"
release = 1
description = "demo"
license = "MIT"
arch = "x86_64"

[[sources]]
type = "local"
path = "{path}"

[pipeline.compile]
executor = "shell"
isolation = "none"
script = "true"
"#
        ))
        .expect("valid manifest")
    }

    /// ADR-0054 `[INV-SRC-01]`: the build key — the sole input to the closure
    /// fingerprint that addresses the CAS — must follow a local source's bytes.
    /// A key that does not move is a CAS hit that redeploys the stale part.
    #[test]
    fn build_key_follows_local_source_content() {
        let root = tempfile::tempdir().unwrap();
        let plan_dir = root.path().join("plan");
        std::fs::create_dir_all(&plan_dir).unwrap();
        let unit = plan_dir.join("demo.service");
        std::fs::write(&unit, "ExecStart=/bin/old\n").unwrap();

        let mut config = GlobalConfig::default();
        config.general.source_dir = root.path().join("sources");
        let foundry = Foundry::new(config);
        let manifest = local_manifest("demo.service");

        let before = foundry.compute_build_key(
            &manifest,
            &foundry.resolve_sources(&manifest, &plan_dir).unwrap(),
        );

        // Same length, different bytes, and a bumped mtime: content is what counts.
        std::fs::write(&unit, "ExecStart=/bin/new\n").unwrap();
        let after = foundry.compute_build_key(
            &manifest,
            &foundry.resolve_sources(&manifest, &plan_dir).unwrap(),
        );

        assert_ne!(
            before, after,
            "editing a local source must change the build key"
        );

        // Re-resolving identical content (even after a re-stat) must be stable,
        // or every build would miss the CAS.
        let stable = foundry.compute_build_key(
            &manifest,
            &foundry.resolve_sources(&manifest, &plan_dir).unwrap(),
        );
        assert_eq!(after, stable);
    }

    /// ADR-0054 `[INV-SRC-04]`: a plan with a non-content-addressable source is
    /// reported volatile, which is what denies it CAS and checkpoint reuse.
    #[test]
    fn volatile_sources_are_reported_for_abstention() {
        let root = tempfile::tempdir().unwrap();
        let plan_dir = root.path().join("plan");
        std::fs::create_dir_all(&plan_dir).unwrap();

        let mut config = GlobalConfig::default();
        config.general.source_dir = root.path().join("sources");
        let foundry = Foundry::new(config);

        let manifest = PlanManifest::parse(
            r#"
name = "demo"
version = "1.0.0"
release = 1
description = "demo"
license = "MIT"
arch = "x86_64"

[[sources]]
type = "git"
url = "https://example.invalid/demo.git"
ref = "main"
git_metadata = true
"#,
        )
        .unwrap();

        assert!(
            foundry
                .resolve_sources(&manifest, &plan_dir)
                .unwrap()
                .is_volatile()
        );
    }
}
