//! Wave-graduating multi-line pipeline viewport and terminal progress coordination (ADR-0061).
//!
//! Coordinates persistent lines, the `Executing` multi-line wave viewport
//! (with 1-line vertical sub-stage drill-downs aligned at Column 2, cross-wave
//! parallel pre-fetch status, watermark graduation into scrollback, and inline
//! stage failure expansion), and the fallback single-line bar for standalone commands.

use std::collections::{BTreeMap, HashSet};
use std::io::{IsTerminal, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use unicode_width::UnicodeWidthStr;
use wright_model::pipeline::{PipelineNode, PlanOutcome};

use crate::util::diagnostic::StageFailureDrilldown;
use crate::util::display::format_bytes;
use crate::util::logging::{
    ANSI_BOLD, ANSI_BOLD_CYAN, ANSI_BOLD_GREEN, ANSI_BOLD_RED, ANSI_DIM, ANSI_DIM_GREEN,
    VERB_WIDTH, color_enabled, style, verb_style_code,
};
use crate::util::panel::{SummaryCounts, format_execution_summary};
use crate::util::term;

/// Minimum interval between two progress redraws (20 FPS ceiling).
const THROTTLE: Duration = Duration::from_millis(50);
/// Preferred width of the fallback bar itself, before terminal-width adaptation.
const BAR_WIDTH: usize = 20;
/// Maximum number of concurrent labels rendered on the fallback single row.
const MAX_LABELS: usize = 6;

/// Specification for one plan inside a wave of [`PipelineViewport`].
#[derive(Clone, Debug)]
pub struct ViewportPlanSpec {
    pub name: String,
    pub nodes: Vec<PipelineNode>,
    pub blocker: Option<String>,
    pub is_rebuild: bool,
    pub is_cached: bool,
}

/// Specification for one wave inside [`PipelineViewport`].
#[derive(Clone, Debug)]
pub struct ViewportWaveSpec {
    pub plans: Vec<ViewportPlanSpec>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum NodeStatus {
    Pending,
    Active { started: Instant },
    Completed { duration: Duration },
    Failed { duration: Duration },
}

#[derive(Clone, Debug)]
struct PlanViewportState {
    name: String,
    nodes: Vec<(PipelineNode, NodeStatus)>,
    blocker: Option<String>,
    is_rebuild: bool,
    is_cached: bool,
    started_at: Option<Instant>,
    total_duration: Duration,
    outcome: Option<PlanOutcome>,
    active_substage: Option<String>,
    live_tail: Option<String>,
    fetch_detail: Option<String>,
    failure_drilldown: Option<StageFailureDrilldown>,
}

impl PlanViewportState {
    fn from_spec(spec: ViewportPlanSpec) -> Self {
        let nodes = spec
            .nodes
            .into_iter()
            .map(|n| (n, NodeStatus::Pending))
            .collect();
        Self {
            name: spec.name,
            nodes,
            blocker: spec.blocker,
            is_rebuild: spec.is_rebuild,
            is_cached: spec.is_cached,
            started_at: None,
            total_duration: Duration::ZERO,
            outcome: None,
            active_substage: None,
            live_tail: None,
            fetch_detail: None,
            failure_drilldown: None,
        }
    }

    fn is_terminal(&self) -> bool {
        self.outcome.is_some()
    }

    fn set_cached(&mut self, deploy: bool) {
        self.is_cached = true;
        let chain = if deploy {
            PipelineNode::CACHED_INSTALL_CHAIN
        } else {
            &[PipelineNode::Restore][..]
        };
        self.nodes = chain.iter().map(|&n| (n, NodeStatus::Pending)).collect();
    }

    fn start_node(&mut self, target_node: PipelineNode, now: Instant) {
        if self.started_at.is_none() {
            self.started_at = Some(now);
        }
        let mut seen_target = false;
        for (node, status) in &mut self.nodes {
            if *node == target_node {
                seen_target = true;
                if matches!(status, NodeStatus::Pending) {
                    *status = NodeStatus::Active { started: now };
                }
            } else if !seen_target {
                // Only auto-complete preceding nodes when advancing past Fetch
                // (during Active Wave execution). Starting Fetch in a Pending
                // Wave never touches later nodes.
                if target_node != PipelineNode::Fetch {
                    match *status {
                        NodeStatus::Active { started } => {
                            *status = NodeStatus::Completed {
                                duration: now.saturating_duration_since(started),
                            };
                        }
                        NodeStatus::Pending => {
                            *status = NodeStatus::Completed {
                                duration: Duration::ZERO,
                            };
                        }
                        _ => {}
                    }
                }
            }
        }
        if target_node != PipelineNode::Build {
            self.active_substage = None;
            self.live_tail = None;
        }
        if target_node != PipelineNode::Fetch {
            self.fetch_detail = None;
        }
    }

    fn finish_node(&mut self, target_node: PipelineNode, now: Instant) {
        for (node, status) in &mut self.nodes {
            if *node == target_node {
                match *status {
                    NodeStatus::Active { started } => {
                        *status = NodeStatus::Completed {
                            duration: now.saturating_duration_since(started),
                        };
                    }
                    NodeStatus::Pending => {
                        *status = NodeStatus::Completed {
                            duration: Duration::ZERO,
                        };
                    }
                    _ => {}
                }
            }
        }
        if target_node == PipelineNode::Fetch {
            self.fetch_detail = None;
        }
        if target_node == PipelineNode::Build {
            self.active_substage = None;
            self.live_tail = None;
        }
    }

    fn finish_plan(&mut self, outcome: PlanOutcome, now: Instant) {
        for (_, status) in &mut self.nodes {
            if let NodeStatus::Active { started } = *status {
                *status = NodeStatus::Completed {
                    duration: now.saturating_duration_since(started),
                };
            }
        }
        let total = self
            .nodes
            .iter()
            .filter_map(|(_, st)| match st {
                NodeStatus::Completed { duration } => Some(*duration),
                _ => None,
            })
            .sum::<Duration>();
        self.total_duration = if total > Duration::ZERO {
            total
        } else {
            self.started_at
                .map(|s| now.saturating_duration_since(s))
                .unwrap_or(Duration::ZERO)
        };
        self.active_substage = None;
        self.live_tail = None;
        self.fetch_detail = None;
        self.outcome = Some(if outcome == PlanOutcome::Built && self.is_rebuild {
            PlanOutcome::Rebuilt
        } else {
            outcome
        });
    }

    fn fail_plan(
        &mut self,
        failed_node: PipelineNode,
        drilldown: StageFailureDrilldown,
        now: Instant,
    ) {
        for (node, status) in &mut self.nodes {
            if *node == failed_node {
                let dur = match *status {
                    NodeStatus::Active { started } => now.saturating_duration_since(started),
                    NodeStatus::Completed { duration } => duration,
                    _ => self
                        .started_at
                        .map(|s| now.saturating_duration_since(s))
                        .unwrap_or(Duration::ZERO),
                };
                *status = NodeStatus::Failed { duration: dur };
                break;
            } else if let NodeStatus::Active { started } = *status {
                *status = NodeStatus::Completed {
                    duration: now.saturating_duration_since(started),
                };
            }
        }
        self.active_substage = None;
        self.live_tail = None;
        self.fetch_detail = None;
        self.failure_drilldown = Some(drilldown);
        self.outcome = Some(PlanOutcome::Failed);
    }
}

#[derive(Clone, Debug)]
struct PipelineViewport {
    waves: Vec<Vec<PlanViewportState>>,
    active_wave_idx: usize,
    graduated_waves: usize,
    plan_width: usize,
    quiet: bool,
    header_printed: bool,
}

impl PipelineViewport {
    fn new(specs: Vec<ViewportWaveSpec>, quiet: bool) -> Self {
        let mut max_name = 10usize;
        let waves: Vec<Vec<PlanViewportState>> = specs
            .into_iter()
            .map(|w| {
                w.plans
                    .into_iter()
                    .map(|p| {
                        max_name = max_name.max(term::visible_width(&p.name));
                        PlanViewportState::from_spec(p)
                    })
                    .collect()
            })
            .collect();
        Self {
            waves,
            active_wave_idx: 0,
            graduated_waves: 0,
            plan_width: max_name,
            quiet,
            header_printed: false,
        }
    }

    fn find_plan_mut(&mut self, name: &str) -> Option<&mut PlanViewportState> {
        let base = name.trim_end_matches(":bootstrap");
        for wave in &mut self.waves {
            for plan in wave {
                if plan.name == name || plan.name == base {
                    return Some(plan);
                }
            }
        }
        None
    }

    fn counts(&self) -> SummaryCounts {
        let mut counts = SummaryCounts::default();
        for wave in &self.waves {
            for plan in wave {
                match plan.outcome {
                    Some(PlanOutcome::Built) => counts.built += 1,
                    Some(PlanOutcome::Restored) => counts.restored += 1,
                    Some(PlanOutcome::Rebuilt) => counts.rebuilt += 1,
                    Some(PlanOutcome::Inhibited) => counts.inhibited += 1,
                    Some(PlanOutcome::Failed) => counts.failed += 1,
                    Some(PlanOutcome::Blocked) => counts.blocked += 1,
                    None => {}
                }
            }
        }
        counts
    }

    fn render_wave_lines(&self, wave_idx: usize, now: Instant, width: usize) -> Vec<String> {
        let mut lines = Vec::new();
        let multi_wave = self.waves.len() > 1;
        if multi_wave {
            lines.push(format!(
                "  {}",
                style(&format!("Wave {}", wave_idx + 1), ANSI_DIM)
            ));
        }
        let is_active_wave = wave_idx <= self.active_wave_idx;
        let col2_indent = " ".repeat(4 + self.plan_width + 2);

        for plan in &self.waves[wave_idx] {
            let name_pad = " ".repeat(
                self.plan_width
                    .saturating_sub(term::visible_width(&plan.name)),
            );
            let styled_name = if matches!(plan.outcome, Some(PlanOutcome::Failed)) {
                style(&plan.name, ANSI_BOLD_RED)
            } else if is_active_wave && !plan.is_terminal() {
                style(&plan.name, ANSI_BOLD)
            } else if matches!(
                plan.outcome,
                Some(PlanOutcome::Inhibited | PlanOutcome::Blocked)
            ) || !is_active_wave
            {
                style(&plan.name, ANSI_DIM)
            } else {
                plan.name.clone()
            };

            let status_str = if is_active_wave {
                render_active_wave_plan_status(plan, now)
            } else {
                render_pending_wave_plan_status(plan, wave_idx, now)
            };

            let row = format!("    {styled_name}{name_pad}  {status_str}");
            lines.push(if width == usize::MAX {
                row
            } else {
                term::truncate_ansi(&row, width, "...")
            });

            // Vertical drill-down aligned at Column 2
            if let Some(ref drilldown) = plan.failure_drilldown {
                if !drilldown.summary_line.is_empty() {
                    let line = format!(
                        "{col2_indent}{}",
                        style(&drilldown.summary_line, ANSI_BOLD_RED)
                    );
                    lines.push(if width == usize::MAX {
                        line
                    } else {
                        term::truncate_ansi(&line, width, "...")
                    });
                }
                for tail_line in &drilldown.tail_lines {
                    let line = format!("{col2_indent}{tail_line}");
                    lines.push(if width == usize::MAX {
                        line
                    } else {
                        term::truncate_ansi(&line, width, "...")
                    });
                }
                if let Some(ref log_path) = drilldown.log_path {
                    let line = format!(
                        "{col2_indent}{}",
                        style(&format!("log {}", log_path.display()), ANSI_DIM)
                    );
                    lines.push(line);
                }
            } else if !plan.is_terminal() {
                let drill_text = if let Some(ref detail) = plan.fetch_detail {
                    Some(detail.clone())
                } else if is_active_wave && let Some(ref substage) = plan.active_substage {
                    match plan.live_tail.as_deref() {
                        Some(tail) if !tail.is_empty() => Some(format!("{substage} {tail}")),
                        _ => Some(substage.clone()),
                    }
                } else {
                    None
                };

                if let Some(text) = drill_text {
                    let plain_drill = format!("{col2_indent}{text}");
                    let truncated = if width == usize::MAX {
                        plain_drill
                    } else {
                        term::truncate_visible(&plain_drill, width, "...")
                    };
                    let styled =
                        format!("{col2_indent}{}", style(truncated.trim_start(), ANSI_DIM));
                    lines.push(styled);
                }
            }
        }
        lines
    }
}

fn format_node_settled_duration(d: Duration) -> String {
    let secs = d.as_secs_f64();
    if secs >= 60.0 {
        let total = d.as_secs();
        format!("{:02}:{:02}", total / 60, total % 60)
    } else {
        format!("{:.1}s", secs.max(0.1))
    }
}

fn format_node_live_timer(started: Instant, now: Instant) -> String {
    let secs = now.saturating_duration_since(started).as_secs();
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

fn render_active_wave_plan_status(plan: &PlanViewportState, now: Instant) -> String {
    match plan.outcome {
        Some(PlanOutcome::Built) => format!(
            "{} {}",
            style("built", ANSI_BOLD_GREEN),
            style(&format_node_settled_duration(plan.total_duration), ANSI_DIM)
        ),
        Some(PlanOutcome::Restored) => format!(
            "{} {}",
            style("restored", ANSI_BOLD_GREEN),
            style(&format_node_settled_duration(plan.total_duration), ANSI_DIM)
        ),
        Some(PlanOutcome::Rebuilt) => format!(
            "{} {}",
            style("rebuilt", ANSI_BOLD_GREEN),
            style(&format_node_settled_duration(plan.total_duration), ANSI_DIM)
        ),
        Some(PlanOutcome::Inhibited) => style("inhibited, abi unchanged", ANSI_DIM),
        Some(PlanOutcome::Blocked) => {
            let blocker = plan.blocker.as_deref().unwrap_or("upstream");
            style(&format!("blocked by {blocker}"), ANSI_DIM)
        }
        Some(PlanOutcome::Failed) | None => {
            let arrow = style(" -> ", ANSI_DIM);
            let mut rendered_nodes = Vec::with_capacity(plan.nodes.len());
            for (node, status) in &plan.nodes {
                let label = node.label();
                let part = match status {
                    NodeStatus::Completed { duration } => style(
                        &format!("{label} {}", format_node_settled_duration(*duration)),
                        ANSI_DIM_GREEN,
                    ),
                    NodeStatus::Active { started } => {
                        let color = match node {
                            PipelineNode::Fetch | PipelineNode::Restore => ANSI_BOLD_CYAN,
                            _ => ANSI_BOLD_GREEN,
                        };
                        style(
                            &format!("{label} {}", format_node_live_timer(*started, now)),
                            color,
                        )
                    }
                    NodeStatus::Failed { duration } => style(
                        &format!("{label} {}", format_node_live_timer(now - *duration, now)),
                        ANSI_BOLD_RED,
                    ),
                    NodeStatus::Pending => style(label, ANSI_DIM),
                };
                rendered_nodes.push(part);
            }
            rendered_nodes.join(&arrow)
        }
    }
}

fn render_pending_wave_plan_status(
    plan: &PlanViewportState,
    wave_idx: usize,
    now: Instant,
) -> String {
    match plan.outcome {
        Some(PlanOutcome::Inhibited) => return style("inhibited, abi unchanged", ANSI_DIM),
        Some(PlanOutcome::Blocked) => {
            let blocker = plan.blocker.as_deref().unwrap_or("upstream");
            return style(&format!("blocked by {blocker}"), ANSI_DIM);
        }
        _ => {}
    }

    let fallback_blocker = format!("wave {}", wave_idx);
    let blocker = plan.blocker.as_deref().unwrap_or(&fallback_blocker);
    let wait_str = format!("waiting on {blocker}");

    if plan.is_cached {
        return style(&format!("cached, {wait_str}"), ANSI_DIM);
    }

    if let Some((PipelineNode::Fetch, status)) = plan.nodes.first() {
        match status {
            NodeStatus::Active { started } => {
                let timer = format_node_live_timer(*started, now);
                return format!(
                    "{}{}",
                    style(&format!("fetch {timer}"), ANSI_BOLD_CYAN),
                    style(&format!(", {wait_str}"), ANSI_DIM)
                );
            }
            NodeStatus::Completed { duration } => {
                let dur = format_node_settled_duration(*duration);
                return format!(
                    "{}{}",
                    style(&format!("fetched {dur}"), ANSI_DIM_GREEN),
                    style(&format!(", {wait_str}"), ANSI_DIM)
                );
            }
            _ => {}
        }
    }

    style(&wait_str, ANSI_DIM)
}

#[derive(Clone, Debug)]
struct ActiveItem {
    verb: String,
    target: String,
    bytes_done: Option<u64>,
    bytes_total: Option<u64>,
}

#[derive(Default)]
struct ProgressState {
    active: BTreeMap<u64, ActiveItem>,
    total: Option<usize>,
    completed: usize,
    phase: Option<String>,
    finished: bool,
    drawn: bool,
    drawn_lines: usize,
    last_draw: Option<Instant>,
    last_render: String,
    viewport: Option<PipelineViewport>,
}

static STATE: LazyLock<Mutex<ProgressState>> =
    LazyLock::new(|| Mutex::new(ProgressState::default()));
static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static TICKER: std::sync::Once = std::sync::Once::new();
static VIEWPORT_ACTIVE: AtomicBool = AtomicBool::new(false);
static RENDERED_VIEWPORT_FAILURE: AtomicBool = AtomicBool::new(false);

fn lock() -> MutexGuard<'static, ProgressState> {
    STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn dynamic_enabled() -> bool {
    std::io::stderr().is_terminal()
}

/// Whether an `Executing` multi-line pipeline viewport is currently active.
pub fn is_viewport_active() -> bool {
    VIEWPORT_ACTIVE.load(Ordering::Relaxed)
}

/// Whether an interactive TTY viewport already rendered the failure drill-down
/// and `Summary` in place.
pub fn has_rendered_viewport_failure() -> bool {
    RENDERED_VIEWPORT_FAILURE.load(Ordering::Relaxed)
}

fn ensure_ticker() {
    if !dynamic_enabled() {
        return;
    }
    TICKER.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("wright-progress".to_string())
            .spawn(|| {
                loop {
                    std::thread::sleep(THROTTLE);
                    let mut state = lock();
                    if dynamic_enabled()
                        && !state.finished
                        && (state.viewport.is_some() || !state.active.is_empty())
                    {
                        draw_locked(&mut state);
                    }
                }
            });
    });
}

/// RAII guard for a multi-wave `Executing` viewport (ADR-0061).
pub struct PipelineViewportGuard {
    active: bool,
}

impl PipelineViewportGuard {
    pub fn begin(waves: Vec<ViewportWaveSpec>, quiet: bool) -> Self {
        ensure_ticker();
        RENDERED_VIEWPORT_FAILURE.store(false, Ordering::Relaxed);
        let mut state = lock();
        erase_locked(&mut state);
        let mut vp = PipelineViewport::new(waves, quiet);
        if !quiet && dynamic_enabled() {
            let mut stderr = std::io::stderr().lock();
            let header = format!("\n{}\n", style("Executing", ANSI_BOLD));
            let _ = stderr.write_all(header.as_bytes());
            let _ = stderr.flush();
            vp.header_printed = true;
        }
        state.viewport = Some(vp);
        state.finished = false;
        state.last_render.clear();
        state.last_draw = None;
        VIEWPORT_ACTIVE.store(true, Ordering::Relaxed);
        if dynamic_enabled() {
            draw_locked(&mut state);
        }
        Self { active: true }
    }

    /// Settle all waves, emit the `Summary` block, and deactivate the viewport.
    pub fn finish_with_summary(&mut self, elapsed: Duration) -> SummaryCounts {
        self.active = false;
        viewport_settle_and_summarize(elapsed)
    }
}

impl Drop for PipelineViewportGuard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        let mut state = lock();
        erase_locked(&mut state);
        state.viewport = None;
        state.finished = true;
        VIEWPORT_ACTIVE.store(false, Ordering::Relaxed);
    }
}

/// Switch `wave_idx` to be the active executing wave, graduating completed waves
/// before it into permanent scrollback.
pub fn viewport_activate_wave(wave_idx: usize) {
    let mut state = lock();
    let now = Instant::now();
    let dynamic = dynamic_enabled();
    if dynamic {
        erase_locked(&mut state);
    }
    if let Some(ref mut vp) = state.viewport {
        vp.active_wave_idx = wave_idx;
        if dynamic && !vp.quiet {
            let width = term::safe_terminal_width();
            let mut stderr = std::io::stderr().lock();
            while vp.graduated_waves < wave_idx && vp.graduated_waves < vp.waves.len() {
                for line in vp.render_wave_lines(vp.graduated_waves, now, width) {
                    let _ = stderr.write_all(line.as_bytes());
                    let _ = stderr.write_all(b"\n");
                }
                vp.graduated_waves += 1;
            }
            let _ = stderr.flush();
        }
    }
    state.last_draw = None;
    if dynamic {
        draw_locked(&mut state);
    }
}

/// Mark a plan as using a cached build (`restore -> deploy`).
pub fn viewport_set_cached(plan: &str, deploy: bool) {
    let mut state = lock();
    if let Some(ref mut vp) = state.viewport
        && let Some(p) = vp.find_plan_mut(plan)
    {
        p.set_cached(deploy);
    }
    if dynamic_enabled() {
        draw_locked(&mut state);
    }
}

/// Start a macro-lifecycle node (`Fetch`, `Restore`, `Build`, `Seal`, `Deploy`) on `plan`.
pub fn viewport_start_node(plan: &str, node: PipelineNode) {
    let mut state = lock();
    let now = Instant::now();
    if let Some(ref mut vp) = state.viewport
        && let Some(p) = vp.find_plan_mut(plan)
    {
        p.start_node(node, now);
    }
    if dynamic_enabled() {
        draw_locked(&mut state);
    }
}

/// Mark a macro-lifecycle node (`Fetch`, `Restore`, `Build`, `Seal`, `Deploy`) completed on `plan`.
pub fn viewport_finish_node(plan: &str, node: PipelineNode) {
    let mut state = lock();
    let now = Instant::now();
    if let Some(ref mut vp) = state.viewport
        && let Some(p) = vp.find_plan_mut(plan)
    {
        p.finish_node(node, now);
    }
    if dynamic_enabled() {
        draw_locked(&mut state);
    }
}

/// Mark `plan` as completed with `outcome` (`Built`, `Restored`, `Rebuilt`, `Inhibited`).
pub fn viewport_finish_plan(plan: &str, outcome: PlanOutcome) {
    let mut state = lock();
    let now = Instant::now();
    if let Some(ref mut vp) = state.viewport
        && let Some(p) = vp.find_plan_mut(plan)
    {
        p.finish_plan(outcome, now);
    }
    if dynamic_enabled() {
        draw_locked(&mut state);
    }
}

/// Mark `plan` as inhibited due to unchanged ABI.
pub fn viewport_inhibit_plan(plan: &str) {
    viewport_finish_plan(plan, PlanOutcome::Inhibited);
}

/// Mark `plan` as failed on `failed_node`, expanding its inline drill-down and
/// marking downstream plans in later waves as `Blocked`.
pub fn viewport_fail_plan(plan: &str, failed_node: PipelineNode, drilldown: StageFailureDrilldown) {
    let mut state = lock();
    let now = Instant::now();
    let base = plan.trim_end_matches(":bootstrap").to_string();
    if let Some(ref mut vp) = state.viewport {
        if let Some(p) = vp.find_plan_mut(plan) {
            p.fail_plan(failed_node, drilldown, now);
        }
        let active_idx = vp.active_wave_idx;
        for wave in vp.waves.iter_mut().skip(active_idx + 1) {
            for downstream in wave.iter_mut() {
                if downstream.outcome.is_none() {
                    downstream.blocker = Some(base.clone());
                    downstream.outcome = Some(PlanOutcome::Blocked);
                }
            }
        }
    }
    state.last_draw = None;
    if dynamic_enabled() {
        draw_locked(&mut state);
    }
}

/// Update the live 1-line build output tail for `plan` in `stage_name`.
pub fn record_plan_output_line(plan: &str, stage_name: &str, line: &str) {
    let mut state = lock();
    if let Some(ref mut vp) = state.viewport
        && let Some(p) = vp.find_plan_mut(plan)
    {
        p.active_substage = Some(term::sanitize_single_line(stage_name));
        let clean = term::compact_paths_in_text(&term::sanitize_single_line(line));
        if !clean.trim().is_empty() {
            p.live_tail = Some(clean.trim().to_string());
        }
    }
    drop(state);
    redraw();
}

/// Settle all remaining waves to stderr and print the `Summary` block (ADR-0061).
pub fn viewport_settle_and_summarize(elapsed: Duration) -> SummaryCounts {
    let mut state = lock();
    let now = Instant::now();
    let dynamic = dynamic_enabled();
    if dynamic {
        erase_locked(&mut state);
    }

    let Some(mut vp) = state.viewport.take() else {
        VIEWPORT_ACTIVE.store(false, Ordering::Relaxed);
        return SummaryCounts::default();
    };
    state.finished = true;
    VIEWPORT_ACTIVE.store(false, Ordering::Relaxed);

    let counts = vp.counts();
    if !vp.quiet {
        let width = if dynamic {
            term::safe_terminal_width()
        } else {
            usize::MAX
        };
        let mut stderr = std::io::stderr().lock();
        if !vp.header_printed {
            let header = format!("\n{}\n", style("Executing", ANSI_BOLD));
            let _ = stderr.write_all(header.as_bytes());
            vp.header_printed = true;
        }
        while vp.graduated_waves < vp.waves.len() {
            for line in vp.render_wave_lines(vp.graduated_waves, now, width) {
                let _ = stderr.write_all(line.as_bytes());
                let _ = stderr.write_all(b"\n");
            }
            vp.graduated_waves += 1;
        }
        let _ = stderr.write_all(b"\n");
        for line in format_execution_summary(counts, elapsed) {
            let _ = stderr.write_all(line.as_bytes());
            let _ = stderr.write_all(b"\n");
        }
        let _ = stderr.flush();
        if dynamic && counts.failed > 0 {
            RENDERED_VIEWPORT_FAILURE.store(true, Ordering::Relaxed);
        }
    }

    counts
}

/// Start a workflow progress session (fallback single-line bar when no viewport is active).
pub struct ProgressSession {
    active: bool,
}

impl ProgressSession {
    pub fn begin(total: usize, verb: &str) -> Self {
        ensure_ticker();
        let mut state = lock();
        state.total = Some(total);
        state.completed = 0;
        state.phase = Some(term::sanitize_single_line(verb));
        state.finished = false;
        state.last_render.clear();
        drop(state);
        redraw();
        Self { active: true }
    }

    pub fn task_finished(&self) {
        if self.active {
            task_finished();
        }
    }
}

/// Mark one scheduled task complete. No-op when no session is active.
pub fn task_finished() {
    let mut state = lock();
    if state.total.is_none() {
        return;
    }
    state.completed = state.completed.saturating_add(1);
    if let Some(total) = state.total {
        state.completed = state.completed.min(total);
    }
    drop(state);
    redraw();
}

impl Drop for ProgressSession {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        let mut state = lock();
        if state.viewport.is_none() {
            erase_locked(&mut state);
            state.active.clear();
            state.total = None;
            state.completed = 0;
            state.phase = None;
            state.finished = true;
            state.last_render.clear();
        }
    }
}

fn extract_plan_and_file(target: &str) -> (&str, Option<&str>) {
    let trimmed = target.trim();
    if let Some((file, scope)) = trimmed.rsplit_once(" (")
        && let Some(scope) = scope.strip_suffix(')')
        && !scope.is_empty()
    {
        return (scope.trim(), Some(file.trim()));
    }
    (trimmed, None)
}

/// Open a live span. Updates both the active viewport (when present) and the
/// fallback single-line tracker.
pub fn open_span(verb: &str, target: &str) -> u64 {
    ensure_ticker();
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let now = Instant::now();
    let mut state = lock();
    let verb_clean = term::sanitize_single_line(verb);
    let target_clean = term::sanitize_single_line(target);

    if let Some(ref mut vp) = state.viewport {
        let (plan_name, file_opt) = extract_plan_and_file(&target_clean);
        if let Some(p) = vp.find_plan_mut(plan_name) {
            match verb_clean.as_str() {
                "Fetching" | "Downloading" | "Verifying" | "Extracting" | "Submodules" => {
                    p.start_node(PipelineNode::Fetch, now);
                    if let Some(f) = file_opt {
                        let sub = stage_label(&verb_clean);
                        p.fetch_detail = Some(format!("{sub} {f}"));
                    }
                }
                "Preparing" | "Configuring" | "Compiling" | "Checking" | "Staging" | "Patching" => {
                    p.start_node(PipelineNode::Build, now);
                    p.active_substage = Some(stage_label(&verb_clean).to_string());
                    p.live_tail = None;
                }
                "Sealing" => {
                    p.start_node(PipelineNode::Seal, now);
                }
                "Deploying" => {
                    p.start_node(PipelineNode::Deploy, now);
                }
                _ => {}
            }
        }
    }

    state.active.insert(
        id,
        ActiveItem {
            verb: verb_clean,
            target: target_clean,
            bytes_done: None,
            bytes_total: None,
        },
    );
    state.finished = false;
    drop(state);
    redraw();
    id
}

/// Remove a live span.
pub fn close_span(id: u64) {
    let mut state = lock();
    state.active.remove(&id);
    drop(state);
    redraw();
}

/// Update a live span's target and optional byte counters.
pub fn update_span(
    id: u64,
    target: Option<String>,
    bytes_done: Option<u64>,
    bytes_total: Option<u64>,
) {
    let mut state = lock();
    let Some(item) = state.active.get_mut(&id) else {
        return;
    };
    if let Some(target) = target {
        item.target = term::sanitize_single_line(&target);
    }
    if let Some(done) = bytes_done {
        item.bytes_done = Some(done);
    }
    if let Some(total) = bytes_total {
        item.bytes_total = Some(total);
    }
    let item_clone = item.clone();
    if let Some(ref mut vp) = state.viewport {
        let (plan_name, file_opt) = extract_plan_and_file(&item_clone.target);
        if let Some(p) = vp.find_plan_mut(plan_name)
            && let Some(done) = item_clone.bytes_done
        {
            let file_label = file_opt.unwrap_or(&p.name);
            let progress_str = match item_clone.bytes_total {
                Some(total) if total > 0 => {
                    format!(
                        "download {file_label} {} / {}",
                        format_bytes(done),
                        format_bytes(total)
                    )
                }
                _ => format!("download {file_label} {}", format_bytes(done)),
            };
            p.fetch_detail = Some(progress_str);
        }
    }
    drop(state);
    redraw();
}

/// Record byte progress on an in-flight `cli_span!`.
pub fn record_bytes(span: &tracing::Span, transferred: u64, total: u64) {
    span.record("bytes_done", transferred);
    if total > 0 {
        span.record("bytes_total", total);
    }
}

/// Print a persistent line above the live row / viewport.
pub fn term_println(line: &str) {
    let dynamic = dynamic_enabled();
    let mut state = lock();

    if dynamic {
        erase_locked(&mut state);
    }

    {
        let mut stderr = std::io::stderr().lock();
        let _ = stderr.write_all(line.as_bytes());
        let _ = stderr.write_all(b"\n");
        let _ = stderr.flush();
    }

    if dynamic && !state.finished && (state.viewport.is_some() || !state.active.is_empty()) {
        state.last_draw = None;
        draw_locked(&mut state);
    }
}

/// Print a persistent fragment without a trailing newline. Used for
/// interactive prompts; the live row is erased first.
pub fn term_print(text: &str) {
    let dynamic = dynamic_enabled();
    let mut state = lock();
    if dynamic {
        erase_locked(&mut state);
    }
    {
        let mut stderr = std::io::stderr().lock();
        let _ = stderr.write_all(text.as_bytes());
        let _ = stderr.flush();
    }
    if dynamic && !state.finished && (state.viewport.is_some() || !state.active.is_empty()) {
        state.last_draw = None;
        draw_locked(&mut state);
    }
}

/// Erase the live row / viewport without ending the workflow.
pub fn clear() {
    let mut state = lock();
    erase_locked(&mut state);
}

/// Erase the live row / viewport and stop redrawing until the next session/span starts.
pub fn stop() {
    let mut state = lock();
    stop_locked(&mut state);
}

/// Best-effort stop from a panic hook.
pub fn stop_from_panic() {
    if let Ok(mut state) = STATE.try_lock() {
        stop_locked(&mut state);
    }
}

fn stop_locked(state: &mut ProgressState) {
    erase_locked(state);
    state.finished = true;
    state.active.clear();
    state.viewport = None;
    VIEWPORT_ACTIVE.store(false, Ordering::Relaxed);
    state.total = None;
    state.completed = 0;
    state.phase = None;
    state.last_render.clear();
}

fn redraw() {
    if !dynamic_enabled() {
        return;
    }
    let mut state = lock();
    if !state.finished && (state.viewport.is_some() || !state.active.is_empty()) {
        draw_locked(&mut state);
    }
}

fn erase_locked(state: &mut ProgressState) {
    if !state.drawn || !dynamic_enabled() {
        state.drawn = false;
        state.drawn_lines = 0;
        return;
    }
    let mut stderr = std::io::stderr().lock();
    if state.drawn_lines > 0 {
        let seq = format!("\r\x1b[{}A\x1b[J", state.drawn_lines);
        let _ = stderr.write_all(seq.as_bytes());
    } else {
        let _ = stderr.write_all(b"\r\x1b[K");
    }
    let _ = stderr.flush();
    state.drawn = false;
    state.drawn_lines = 0;
}

fn draw_locked(state: &mut ProgressState) {
    if !dynamic_enabled() || state.finished {
        erase_locked(state);
        return;
    }

    if state.viewport.is_none() && state.active.is_empty() {
        erase_locked(state);
        return;
    }

    let now = Instant::now();
    if let Some(last) = state.last_draw
        && now.duration_since(last) < THROTTLE
    {
        return;
    }

    if let Some(ref vp) = state.viewport {
        if vp.quiet {
            return;
        }
        let width = term::safe_terminal_width();
        let max_rows = term::terminal_height().saturating_sub(2).max(4);
        let mut lines = Vec::new();
        for wave_idx in vp.graduated_waves..vp.waves.len() {
            lines.extend(vp.render_wave_lines(wave_idx, now, width));
        }
        if lines.len() > max_rows {
            let hidden = lines.len() - (max_rows - 1);
            lines.truncate(max_rows - 1);
            lines.push(format!(
                "    {}",
                style(&format!("... {hidden} more lines"), ANSI_DIM)
            ));
        }
        let joined = lines.join("\n");
        if state.drawn && joined == state.last_render {
            state.last_draw = Some(now);
            return;
        }
        erase_locked(state);
        if !lines.is_empty() {
            let mut stderr = std::io::stderr().lock();
            for line in &lines {
                let _ = stderr.write_all(line.as_bytes());
                let _ = stderr.write_all(b"\n");
            }
            let _ = stderr.flush();
            state.drawn = true;
            state.drawn_lines = lines.len();
            state.last_draw = Some(now);
            state.last_render = joined;
        }
        return;
    }

    let line = render(state);
    if state.drawn && line == state.last_render {
        state.last_draw = Some(now);
        return;
    }

    erase_locked(state);
    let mut stderr = std::io::stderr().lock();
    let _ = stderr.write_all(line.as_bytes());
    let _ = stderr.flush();

    state.drawn = true;
    state.drawn_lines = 0;
    state.last_draw = Some(now);
    state.last_render = line;
}

fn render(state: &ProgressState) -> String {
    let width = term::safe_terminal_width();
    let verb = state
        .phase
        .as_deref()
        .or_else(|| state.active.values().next().map(|item| item.verb.as_str()))
        .unwrap_or("Building");

    let total = state.total.unwrap_or(0);
    let completed = if total > 0 {
        state.completed.min(total)
    } else {
        state.completed
    };
    let counts = if total > 0 {
        format!("{completed}/{total}: ")
    } else {
        format!("{} active: ", state.active.len())
    };

    let mut labels: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for item in state.active.values() {
        let label = active_label(item);
        if seen.insert(label.clone()) {
            labels.push(label);
        }
    }
    let mut names = labels.join(", ");
    if labels.len() > MAX_LABELS {
        names = format!(
            "{} +{} more",
            labels[..MAX_LABELS].join(", "),
            labels.len() - MAX_LABELS
        );
    }

    let prefix_width = VERB_WIDTH + 1;
    let counts_width = UnicodeWidthStr::width(counts.as_str());
    let bracket_width = 2;
    let min_names = if names.is_empty() { 0 } else { 10 };
    let fixed = prefix_width + bracket_width + 1 + counts_width + min_names;
    let available = width.saturating_sub(fixed);
    let bar_width = BAR_WIDTH.min(available).max(6);

    let filled = completed
        .saturating_mul(bar_width)
        .checked_div(total)
        .unwrap_or(0)
        .min(bar_width);
    let mut bar = String::with_capacity(bar_width);
    if filled == 0 {
        bar.push('>');
        bar.push_str(&" ".repeat(bar_width.saturating_sub(1)));
    } else if filled >= bar_width {
        bar.push_str(&"=".repeat(bar_width));
    } else {
        bar.push_str(&"=".repeat(filled.saturating_sub(1)));
        bar.push('>');
        bar.push_str(&" ".repeat(bar_width - filled));
    }

    let mut plain = format!(
        "{:>width$} [{}] {}{}",
        verb,
        bar,
        counts,
        names,
        width = VERB_WIDTH
    );

    if term::visible_width(&plain) > width {
        let names_budget = width.saturating_sub(prefix_width + bracket_width + 1 + counts_width);
        if !names.is_empty() && names_budget > 3 {
            names = term::truncate_visible(&names, names_budget, "...");
        }
        plain = format!(
            "{:>width$} [{}] {}{}",
            verb,
            bar,
            counts,
            names,
            width = VERB_WIDTH
        );
    }
    plain = term::truncate_visible(&plain, width, "...");

    let padded = format!("{:>width$}", verb, width = VERB_WIDTH);
    if color_enabled() && plain.starts_with(&padded) {
        format!(
            "{}{}",
            style(&padded, verb_style_code(verb)),
            &plain[padded.len()..]
        )
    } else {
        plain
    }
}

fn active_label(item: &ActiveItem) -> String {
    let stage = stage_label(&item.verb);
    let target = item.target.trim();
    if target.is_empty() {
        return stage.to_string();
    }

    if let Some((_, scope)) = target.rsplit_once(" (")
        && let Some(scope) = scope.strip_suffix(')')
        && !scope.is_empty()
        && !scope.contains(char::is_whitespace)
    {
        return format!("{scope}({stage})");
    }

    if target.contains('(') || target.contains(char::is_whitespace) {
        target.to_string()
    } else {
        format!("{target}({stage})")
    }
}

fn stage_label(verb: &str) -> &str {
    match verb {
        "Fetching" => "fetch",
        "Downloading" => "download",
        "Downloaded" => "download",
        "Verifying" => "verify",
        "Extracting" => "extract",
        "Patching" => "patch",
        "Updating" => "update",
        "Removing" => "remove",
        "Configuring" => "configure",
        "Compiling" => "compile",
        "Building" => "build",
        "Packaging" => "package",
        "Installing" => "install",
        "Installed" => "installed",
        "Preparing" => "prepare",
        "Checking" => "check",
        "Staging" => "staging",
        "Sealing" => "seal",
        "Deploying" => "deploy",
        "Submodules" => "submodule",
        "Cleaning" => "clean",
        "Purging" => "purge",
        "Planning" => "plan",
        _ => "run",
    }
}

/// Remove the source URI's scheme and directory components for a compact
/// source label.
pub fn source_label(uri: &str) -> String {
    let uri = uri.strip_prefix("git+").unwrap_or(uri);
    let uri = uri.strip_prefix("file://").unwrap_or(uri);
    let uri = uri.split('#').next().unwrap_or(uri);
    let tail = uri
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(uri);
    tail.trim_end_matches(".git").to_string()
}

/// Emit a Cargo-style action line plus the structured tracing event for the file log.
#[macro_export]
macro_rules! cli_action {
    ($verb:expr, $($arg:tt)*) => {{
        tracing::info!(verb = %$verb, $($arg)*);
    }};
}

/// Open a tracing span that contributes to the active viewport or fallback progress row.
#[macro_export]
macro_rules! cli_span {
    ($verb:expr, $($arg:tt)*) => {{
        let target = format!($($arg)*);
        tracing::info!(verb = %$verb, "{}", target);
        tracing::info_span!(
            "cli_op",
            verb = %$verb,
            target = %target,
            bytes_done = tracing::field::Empty,
            bytes_total = tracing::field::Empty,
        )
    }};
}

/// Print a `warning:` line. Goes through tracing so file logs match.
#[macro_export]
macro_rules! cli_warn {
    ($($arg:tt)*) => {{
        tracing::warn!($($arg)*);
    }};
}

/// Print a raw CLI message without any level prefix.
#[macro_export]
macro_rules! cli_output {
    ($($arg:tt)*) => {{
        let msg = format!($($arg)*);
        $crate::util::progress::term_println(&$crate::util::term::sanitize_single_line(&msg));
    }};
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_with(
        total: Option<usize>,
        completed: usize,
        active: &[(&str, &str)],
    ) -> ProgressState {
        let mut state = ProgressState {
            total,
            completed,
            phase: Some("Building".to_string()),
            ..ProgressState::default()
        };
        for (index, (verb, target)) in active.iter().enumerate() {
            state.active.insert(
                index as u64,
                ActiveItem {
                    verb: (*verb).to_string(),
                    target: (*target).to_string(),
                    bytes_done: None,
                    bytes_total: None,
                },
            );
        }
        state
    }

    #[test]
    fn aggregate_row_uses_twelve_column_verb_and_counts() {
        let state = state_with(
            Some(45),
            12,
            &[("Compiling", "openssl"), ("Configuring", "curl")],
        );
        let line = term::strip_ansi(&render(&state));
        assert!(line.starts_with("    Building ["), "line: {line}");
        assert!(line.contains("12/45:"), "line: {line}");
        assert!(line.contains("openssl(compile)"), "line: {line}");
        assert!(line.contains("curl(configure)"), "line: {line}");
        assert_eq!(line.lines().count(), 1, "progress must stay one line");
    }

    #[test]
    fn source_scope_becomes_the_aggregate_label() {
        let state = state_with(Some(1), 0, &[("Fetching", "zlib.tar.gz (zlib)")]);
        let line = term::strip_ansi(&render(&state));
        assert!(line.contains("zlib(fetch)"), "line: {line}");
    }

    #[test]
    fn aggregate_row_is_width_bounded() {
        let state = state_with(
            Some(100),
            12,
            &[
                ("Compiling", "a-very-long-package-name"),
                ("Configuring", "another-very-long-package-name"),
            ],
        );
        let width = term::terminal_width();
        let line = term::strip_ansi(&render(&state));
        assert!(
            term::visible_width(&line) <= width,
            "line width {} exceeds terminal {width}: {line}",
            term::visible_width(&line)
        );
    }

    #[test]
    fn source_label_strips_scheme_and_directory() {
        assert_eq!(
            source_label("https://example.com/releases/zlib-1.3.1.tar.gz"),
            "zlib-1.3.1.tar.gz"
        );
        assert_eq!(source_label("git+https://example.com/foo.git"), "foo");
    }

    #[test]
    fn viewport_renders_active_chain_drilldown_and_pending_prefetch() {
        let now = Instant::now();
        let mut vp = PipelineViewport::new(
            vec![
                ViewportWaveSpec {
                    plans: vec![
                        ViewportPlanSpec {
                            name: "openssl".into(),
                            nodes: PipelineNode::SOURCE_INSTALL_CHAIN.to_vec(),
                            blocker: None,
                            is_rebuild: false,
                            is_cached: false,
                        },
                        ViewportPlanSpec {
                            name: "nghttp2".into(),
                            nodes: PipelineNode::SOURCE_INSTALL_CHAIN.to_vec(),
                            blocker: None,
                            is_rebuild: false,
                            is_cached: false,
                        },
                    ],
                },
                ViewportWaveSpec {
                    plans: vec![ViewportPlanSpec {
                        name: "curl".into(),
                        nodes: PipelineNode::SOURCE_INSTALL_CHAIN.to_vec(),
                        blocker: Some("nghttp2".into()),
                        is_rebuild: false,
                        is_cached: false,
                    }],
                },
            ],
            false,
        );

        // openssl finished: start its chain 42s before the render clock so
        // `finish_plan` accumulates a real duration instead of saturating a
        // future timestamp to zero.
        let openssl = vp.find_plan_mut("openssl").unwrap();
        openssl.start_node(PipelineNode::Fetch, now - Duration::from_secs(42));
        openssl.finish_plan(PlanOutcome::Built, now);
        // nghttp2 in build -> compile
        let ng = vp.find_plan_mut("nghttp2").unwrap();
        ng.nodes[0].1 = NodeStatus::Completed {
            duration: Duration::from_millis(800),
        };
        ng.nodes[1].1 = NodeStatus::Active { started: now };
        ng.active_substage = Some("compile".into());
        ng.live_tail = Some("[48/112] cc -O2 -c nghttp2_session.c".into());

        // curl in wave 2 pre-fetching
        let curl = vp.find_plan_mut("curl").unwrap();
        curl.start_node(PipelineNode::Fetch, now);
        curl.fetch_detail = Some("download curl-8.10.0.tar.xz 4.2 MiB / 6.1 MiB".into());

        let w1: Vec<String> = vp
            .render_wave_lines(0, now + Duration::from_secs(19), 120)
            .into_iter()
            .map(|l| term::strip_ansi(&l))
            .collect();
        let w2: Vec<String> = vp
            .render_wave_lines(1, now + Duration::from_secs(3), 120)
            .into_iter()
            .map(|l| term::strip_ansi(&l))
            .collect();

        assert_eq!(w1[0], "  Wave 1");
        assert_eq!(w1[1], "    openssl     built 42.0s");
        assert_eq!(
            w1[2],
            "    nghttp2     fetch 0.8s -> build 00:19 -> seal -> deploy"
        );
        assert_eq!(
            w1[3],
            "                compile [48/112] cc -O2 -c nghttp2_session.c"
        );

        assert_eq!(w2[0], "  Wave 2");
        assert_eq!(w2[1], "    curl        fetch 00:03, waiting on nghttp2");
        assert_eq!(
            w2[2],
            "                download curl-8.10.0.tar.xz 4.2 MiB / 6.1 MiB"
        );
    }

    #[test]
    fn viewport_renders_inline_failure_drilldown_and_blocks_downstream() {
        let now = Instant::now();
        let mut vp = PipelineViewport::new(
            vec![
                ViewportWaveSpec {
                    plans: vec![ViewportPlanSpec {
                        name: "nghttp2".into(),
                        nodes: PipelineNode::SOURCE_INSTALL_CHAIN.to_vec(),
                        blocker: None,
                        is_rebuild: false,
                        is_cached: false,
                    }],
                },
                ViewportWaveSpec {
                    plans: vec![ViewportPlanSpec {
                        name: "curl".into(),
                        nodes: PipelineNode::SOURCE_INSTALL_CHAIN.to_vec(),
                        blocker: Some("nghttp2".into()),
                        is_rebuild: false,
                        is_cached: false,
                    }],
                },
            ],
            false,
        );

        let ng = vp.find_plan_mut("nghttp2").unwrap();
        ng.nodes[0].1 = NodeStatus::Completed {
            duration: Duration::from_millis(800),
        };
        ng.fail_plan(
            PipelineNode::Build,
            StageFailureDrilldown {
                summary_line: "compile exited with code 2".into(),
                tail_lines: vec!["nghttp2_http.c:312:18: error: implicit declaration".into()],
                log_path: Some("/var/log/wright/nghttp2/compile.log".into()),
            },
            now + Duration::from_secs(19),
        );
        let curl = vp.find_plan_mut("curl").unwrap();
        curl.outcome = Some(PlanOutcome::Blocked);

        let w1: Vec<String> = vp
            .render_wave_lines(0, now + Duration::from_secs(19), 120)
            .into_iter()
            .map(|l| term::strip_ansi(&l))
            .collect();
        let w2: Vec<String> = vp
            .render_wave_lines(1, now + Duration::from_secs(19), 120)
            .into_iter()
            .map(|l| term::strip_ansi(&l))
            .collect();

        assert_eq!(
            w1[1],
            "    nghttp2     fetch 0.8s -> build 00:00 -> seal -> deploy"
        );
        assert_eq!(w1[2], "                compile exited with code 2");
        assert_eq!(
            w1[3],
            "                nghttp2_http.c:312:18: error: implicit declaration"
        );
        assert_eq!(
            w1[4],
            "                log /var/log/wright/nghttp2/compile.log"
        );
        assert_eq!(w2[1], "    curl        blocked by nghttp2");
    }
}
