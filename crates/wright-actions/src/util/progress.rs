//! Append-only completion ledger and height-capped ephemeral live deck (ADR-0068).
//!
//! Replaces both the legacy 12-column Cargo bar (ADR-0059) and the multi-wave
//! mutable viewport (ADR-0061) with one unified model:
//!
//! - **Interactive TTY (non-verbose):** Completed plans and failures append once
//!   into permanent scrollback (`built`, `deployed`, `inhibited`, `failed`);
//!   active workers render strictly 1 line each in a height-capped bottom deck
//!   that vanishes when execution finishes.
//! - **Non-TTY / CI:** The live deck is disabled; macro lifecycle transitions
//!   (`fetch`, `build`, `seal`, `deploy`) and terminal outcomes stream line by
//!   line in real time so long builds never look hung.
//! - **Verbose (`-v`):** The live deck yields completely so subprocess output
//!   streams uninterrupted.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::io::{IsTerminal, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use wright_model::pipeline::{PipelineNode, PlanOutcome};

use crate::util::diagnostic::StageFailureDrilldown;
use crate::util::display::format_bytes;
use crate::util::logging::{
    ANSI_BOLD_RED, ANSI_DIM, cli_verbose, cli_warn_count, color_enabled, format_record_with,
    normalize_verb, style,
};
use crate::util::panel::{
    FailureIndexEntry, SummaryCounts, format_execution_summary, format_summary_elapsed,
};
use crate::util::term;

/// Minimum interval between two live-deck redraws (20 FPS ceiling).
const THROTTLE: Duration = Duration::from_millis(50);

#[derive(Clone, Debug)]
struct ActiveWorker {
    name: String,
    node: PipelineNode,
    started_at: Instant,
    node_started_at: Instant,
    substage: Option<String>,
    detail: Option<String>,
    fetch_detail: Option<String>,
}

impl ActiveWorker {
    fn new(name: String, node: PipelineNode, now: Instant) -> Self {
        Self {
            name,
            node,
            started_at: now,
            node_started_at: now,
            substage: None,
            detail: None,
            fetch_detail: None,
        }
    }

    fn set_node(&mut self, node: PipelineNode, now: Instant) {
        if self.node != node {
            self.node = node;
            self.node_started_at = now;
            if node != PipelineNode::Build {
                self.substage = None;
                self.detail = None;
            }
            if node != PipelineNode::Fetch {
                self.fetch_detail = None;
            }
        }
    }

    fn render_line(&self, now: Instant, width: usize) -> String {
        let timer = format_live_timer(self.node_started_at, now);
        let tail = if self.node == PipelineNode::Fetch {
            self.fetch_detail.as_deref()
        } else if self.node == PipelineNode::Build {
            None // handled below to include substage
        } else {
            self.detail.as_deref()
        };

        let body = if self.node == PipelineNode::Build {
            match (self.substage.as_deref(), self.detail.as_deref()) {
                (Some(stage), Some(line)) if !line.is_empty() => {
                    format!(
                        "{}  {}  {}",
                        self.name,
                        style(&timer, ANSI_DIM),
                        style(&format!("{stage} {line}"), ANSI_DIM)
                    )
                }
                (Some(stage), _) => {
                    format!(
                        "{}  {}  {}",
                        self.name,
                        style(&timer, ANSI_DIM),
                        style(stage, ANSI_DIM)
                    )
                }
                (None, Some(line)) if !line.is_empty() => {
                    format!(
                        "{}  {}  {}",
                        self.name,
                        style(&timer, ANSI_DIM),
                        style(line, ANSI_DIM)
                    )
                }
                _ => format!("{}  {}", self.name, style(&timer, ANSI_DIM)),
            }
        } else if let Some(extra) = tail
            && !extra.is_empty()
        {
            format!(
                "{}  {}  {}",
                self.name,
                style(&timer, ANSI_DIM),
                style(extra, ANSI_DIM)
            )
        } else {
            format!("{}  {}", self.name, style(&timer, ANSI_DIM))
        };

        let row = format_record_with(self.node.label(), &body, color_enabled());
        if width == usize::MAX {
            row
        } else {
            term::truncate_ansi(&row, width, "...")
        }
    }
}

#[derive(Clone, Debug)]
struct LiveDeck {
    total_plans: usize,
    completed_plans: usize,
    started_at: Instant,
    workers: BTreeMap<String, ActiveWorker>,
    plan_starts: BTreeMap<String, Instant>,
    last_non_tty_node: BTreeMap<String, PipelineNode>,
    counts: SummaryCounts,
    failures: Vec<FailureIndexEntry>,
    lines_since_last_failure: usize,
    warn_count_start: usize,
    quiet: bool,
}

impl LiveDeck {
    fn new(total_plans: usize, quiet: bool) -> Self {
        Self {
            total_plans,
            completed_plans: 0,
            started_at: Instant::now(),
            workers: BTreeMap::new(),
            plan_starts: BTreeMap::new(),
            last_non_tty_node: BTreeMap::new(),
            counts: SummaryCounts::default(),
            failures: Vec::new(),
            lines_since_last_failure: 0,
            warn_count_start: cli_warn_count(),
            quiet,
        }
    }

    fn render_lines(&self, now: Instant, width: usize, max_height: usize) -> Vec<String> {
        if self.quiet {
            return Vec::new();
        }
        let mut active: Vec<&ActiveWorker> = self.workers.values().collect();
        active.sort_by(|a, b| {
            Reverse(a.node.display_priority())
                .cmp(&Reverse(b.node.display_priority()))
                .then_with(|| a.name.cmp(&b.name))
        });

        let show_progress = self.total_plans > 1;
        let max_workers = max_height
            .saturating_sub(usize::from(show_progress))
            .max(1);
        let overflow = active.len().saturating_sub(max_workers);
        let visible = &active[..active.len().min(max_workers)];

        let mut lines = Vec::with_capacity(visible.len() + usize::from(show_progress));
        for worker in visible {
            lines.push(worker.render_line(now, width));
        }

        if show_progress {
            let elapsed = format_summary_elapsed(now.saturating_duration_since(self.started_at));
            let mut body = format!(
                "{}/{} plans  {}",
                self.completed_plans,
                self.total_plans,
                style(&elapsed, ANSI_DIM)
            );
            if overflow > 0 {
                body.push_str(&format!("  {}", style(&format!("+{overflow} active"), ANSI_DIM)));
            }
            let row = format_record_with("progress", &body, color_enabled());
            lines.push(if width == usize::MAX {
                row
            } else {
                term::truncate_ansi(&row, width, "...")
            });
        }

        lines
    }
}

#[derive(Clone, Debug)]
struct StandaloneSpan {
    verb: String,
    target: String,
    started_at: Instant,
    bytes_done: Option<u64>,
    bytes_total: Option<u64>,
}

impl StandaloneSpan {
    fn render_line(&self, now: Instant, width: usize) -> String {
        let timer = format_live_timer(self.started_at, now);
        let verb = normalize_verb(&self.verb);
        let body = match (self.bytes_done, self.bytes_total) {
            (Some(done), Some(total)) if total > 0 => format!(
                "{}  {}  {}",
                self.target,
                style(&timer, ANSI_DIM),
                style(
                    &format!("{} / {}", format_bytes(done), format_bytes(total)),
                    ANSI_DIM
                )
            ),
            (Some(done), _) => format!(
                "{}  {}  {}",
                self.target,
                style(&timer, ANSI_DIM),
                style(&format_bytes(done), ANSI_DIM)
            ),
            _ => format!("{}  {}", self.target, style(&timer, ANSI_DIM)),
        };
        let row = format_record_with(&verb, &body, color_enabled());
        if width == usize::MAX {
            row
        } else {
            term::truncate_ansi(&row, width, "...")
        }
    }
}

#[derive(Default)]
struct ProgressState {
    spans: BTreeMap<u64, StandaloneSpan>,
    finished: bool,
    drawn: bool,
    drawn_lines: usize,
    last_draw: Option<Instant>,
    last_render: String,
    deck: Option<LiveDeck>,
}

static STATE: LazyLock<Mutex<ProgressState>> =
    LazyLock::new(|| Mutex::new(ProgressState::default()));
static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static TICKER: std::sync::Once = std::sync::Once::new();
static DECK_ACTIVE: AtomicBool = AtomicBool::new(false);
static RENDERED_DECK_FAILURE: AtomicBool = AtomicBool::new(false);

fn lock() -> MutexGuard<'static, ProgressState> {
    STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn live_deck_enabled() -> bool {
    std::io::stderr().is_terminal() && cli_verbose() == 0
}

/// Whether an execution [`LiveDeck`] is currently active.
pub fn is_deck_active() -> bool {
    DECK_ACTIVE.load(Ordering::Relaxed)
}

/// Whether the live deck already emitted the failure drill-down and closing
/// `failed` summary so the fatal error boundary should not duplicate it.
pub fn has_rendered_deck_failure() -> bool {
    RENDERED_DECK_FAILURE.load(Ordering::Relaxed)
}

fn ensure_ticker() {
    if !live_deck_enabled() {
        return;
    }
    TICKER.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("wright-progress".to_string())
            .spawn(|| {
                loop {
                    std::thread::sleep(THROTTLE);
                    let mut state = lock();
                    if live_deck_enabled()
                        && !state.finished
                        && (state.deck.is_some() || !state.spans.is_empty())
                    {
                        draw_locked(&mut state);
                    }
                }
            });
    });
}

fn format_live_timer(started: Instant, now: Instant) -> String {
    let secs = now.saturating_duration_since(started).as_secs();
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

fn format_settled_duration(d: Duration) -> String {
    let secs = d.as_secs_f64();
    if secs >= 60.0 {
        let total = d.as_secs();
        format!("{}m {:02}s", total / 60, total % 60)
    } else {
        format!("{:.1}s", secs.max(0.1))
    }
}

/// RAII guard for a plan-execution [`LiveDeck`] (ADR-0068).
pub struct LiveDeckGuard {
    active: bool,
}

impl LiveDeckGuard {
    pub fn begin(total_plans: usize, quiet: bool) -> Self {
        ensure_ticker();
        RENDERED_DECK_FAILURE.store(false, Ordering::Relaxed);
        let mut state = lock();
        erase_locked(&mut state);
        state.deck = Some(LiveDeck::new(total_plans, quiet));
        state.finished = false;
        state.last_render.clear();
        state.last_draw = None;
        DECK_ACTIVE.store(true, Ordering::Relaxed);
        if live_deck_enabled() {
            draw_locked(&mut state);
        }
        Self { active: true }
    }

    /// Erase the transient deck and print the closing summary (when applicable).
    pub fn finish(&mut self, elapsed: Duration, blocked_plans: usize) -> SummaryCounts {
        self.active = false;
        deck_finish_and_summarize(elapsed, blocked_plans)
    }
}

impl Drop for LiveDeckGuard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        let mut state = lock();
        erase_locked(&mut state);
        state.deck = None;
        state.finished = true;
        DECK_ACTIVE.store(false, Ordering::Relaxed);
    }
}

fn canonical_plan(plan: &str) -> &str {
    plan.trim_end_matches(":bootstrap")
}

/// Mark a macro-lifecycle node (`Fetch`, `Build`, `Seal`, `Deploy`) active for `plan`.
pub fn deck_start_node(plan: &str, node: PipelineNode) {
    let base = canonical_plan(plan).to_string();
    let now = Instant::now();
    let mut state = lock();
    let mut non_tty_line: Option<String> = None;

    if let Some(ref mut deck) = state.deck {
        deck.plan_starts.entry(base.clone()).or_insert(now);
        match deck.workers.get_mut(&base) {
            Some(worker) => worker.set_node(node, now),
            None => {
                let mut w = ActiveWorker::new(base.clone(), node, now);
                if let Some(&start) = deck.plan_starts.get(&base) {
                    w.started_at = start;
                }
                deck.workers.insert(base.clone(), w);
            }
        }
        if !deck.quiet && !std::io::stderr().is_terminal() {
            let changed = deck.last_non_tty_node.get(&base).copied() != Some(node);
            if changed {
                deck.last_non_tty_node.insert(base.clone(), node);
                non_tty_line = Some(format_record_with(node.label(), &base, color_enabled()));
            }
        }
    }

    if let Some(line) = non_tty_line {
        write_permanent_locked(&mut state, &[line]);
        return;
    }

    if live_deck_enabled() {
        draw_locked(&mut state);
    }
}

/// Mark a macro-lifecycle node completed for `plan`. Removes the worker from the
/// live deck if it was only pre-fetching (`Fetch`) so idle plans don't linger.
pub fn deck_finish_node(plan: &str, node: PipelineNode) {
    let base = canonical_plan(plan);
    let mut state = lock();
    if let Some(ref mut deck) = state.deck {
        if node == PipelineNode::Fetch
            && deck
                .workers
                .get(base)
                .is_some_and(|w| w.node == PipelineNode::Fetch)
        {
            deck.workers.remove(base);
        } else if let Some(w) = deck.workers.get_mut(base)
            && w.node == node
        {
            w.substage = None;
            w.detail = None;
            w.fetch_detail = None;
        }
    }
    if live_deck_enabled() {
        draw_locked(&mut state);
    }
}

/// Graduate `plan` into the permanent append-only ledger with `outcome`
/// (`Built`, `Deployed`, `Inhibited`).
pub fn deck_finish_plan(plan: &str, outcome: PlanOutcome) {
    let base = canonical_plan(plan).to_string();
    let now = Instant::now();
    let mut state = lock();

    let permanent = if let Some(ref mut deck) = state.deck {
        let worker = deck.workers.remove(&base);
        let started = deck
            .plan_starts
            .remove(&base)
            .or_else(|| worker.as_ref().map(|w| w.started_at))
            .unwrap_or(now);
        deck.last_non_tty_node.remove(&base);
        deck.completed_plans = deck.completed_plans.saturating_add(1);
        match outcome {
            PlanOutcome::Built => deck.counts.built += 1,
            PlanOutcome::Deployed => deck.counts.deployed += 1,
            PlanOutcome::Inhibited => deck.counts.inhibited += 1,
            PlanOutcome::Failed => deck.counts.failed += 1,
            PlanOutcome::Blocked => deck.counts.blocked += 1,
        }
        if !deck.failures.is_empty() {
            deck.lines_since_last_failure += 1;
        }
        if deck.quiet {
            None
        } else {
            let duration = format_settled_duration(now.saturating_duration_since(started));
            let body = match outcome {
                PlanOutcome::Inhibited => format!("{base}  {}", style("abi unchanged", ANSI_DIM)),
                _ => format!("{base}  {}", style(&duration, ANSI_DIM)),
            };
            Some(format_record_with(outcome.label(), &body, color_enabled()))
        }
    } else {
        None
    };

    if let Some(line) = permanent {
        write_permanent_locked(&mut state, &[line]);
    } else if live_deck_enabled() {
        draw_locked(&mut state);
    }
}

/// Convenience wrapper for ABI rebuild inhibition.
pub fn deck_inhibit_plan(plan: &str) {
    deck_finish_plan(plan, PlanOutcome::Inhibited);
}

/// Graduate a failing plan immediately into the permanent scrollback ledger with
/// its 2-space gutterless log tail and log pointer (ADR-0068).
pub fn deck_fail_plan(plan: &str, _failed_node: PipelineNode, drilldown: StageFailureDrilldown) {
    let base = canonical_plan(plan).to_string();
    let now = Instant::now();
    let mut state = lock();

    let lines = if let Some(ref mut deck) = state.deck {
        let worker = deck.workers.remove(&base);
        let started = deck
            .plan_starts
            .remove(&base)
            .or_else(|| worker.as_ref().map(|w| w.started_at))
            .unwrap_or(now);
        deck.last_non_tty_node.remove(&base);
        deck.completed_plans = deck.completed_plans.saturating_add(1);
        deck.counts.failed += 1;
        deck.lines_since_last_failure = 0;

        let summary = if drilldown.summary_line.is_empty() {
            "stage failed".to_string()
        } else {
            drilldown.summary_line.clone()
        };
        deck.failures.push(FailureIndexEntry {
            plan: base.clone(),
            summary: summary.clone(),
            log_path: drilldown.log_path.clone(),
        });

        if deck.quiet {
            None
        } else {
            let duration = format_settled_duration(now.saturating_duration_since(started));
            let width = if std::io::stderr().is_terminal() {
                term::safe_terminal_width()
            } else {
                usize::MAX
            };
            let mut out = Vec::new();
            let headline_body = format!(
                "{}  {}  {}",
                style(&base, ANSI_BOLD_RED),
                style(&duration, ANSI_DIM),
                summary
            );
            let headline = format_record_with("failed", &headline_body, color_enabled());
            out.push(if width == usize::MAX {
                headline
            } else {
                term::truncate_ansi(&headline, width, "...")
            });
            out.extend(crate::util::diagnostic::format_drilldown_details(&drilldown));
            Some(out)
        }
    } else {
        None
    };

    if let Some(lines) = lines {
        write_permanent_locked(&mut state, &lines);
    }
}

/// Update the live 1-line build output tail for `plan` in `stage_name`.
pub fn record_plan_output_line(plan: &str, stage_name: &str, line: &str) {
    let base = canonical_plan(plan);
    let mut state = lock();
    if let Some(ref mut deck) = state.deck
        && let Some(worker) = deck.workers.get_mut(base)
    {
        worker.substage = Some(term::sanitize_single_line(stage_name));
        let clean = term::compact_paths_in_text(&term::sanitize_single_line(line));
        if !clean.trim().is_empty() {
            worker.detail = Some(clean.trim().to_string());
        }
    }
    drop(state);
    redraw();
}

fn deck_finish_and_summarize(elapsed: Duration, blocked_plans: usize) -> SummaryCounts {
    let mut state = lock();
    if live_deck_enabled() {
        erase_locked(&mut state);
    }

    let Some(mut deck) = state.deck.take() else {
        DECK_ACTIVE.store(false, Ordering::Relaxed);
        return SummaryCounts::default();
    };
    state.finished = true;
    DECK_ACTIVE.store(false, Ordering::Relaxed);

    deck.counts.blocked += blocked_plans;
    let counts = deck.counts;
    let warn_count = cli_warn_count().saturating_sub(deck.warn_count_start);

    if !deck.quiet {
        if counts.failed > 0 {
            let show_index = deck.failures.len() > 1 || deck.lines_since_last_failure > 0;
            let index = if show_index {
                deck.failures.as_slice()
            } else {
                &[]
            };
            let summary = format_execution_summary(counts, elapsed, warn_count, index);
            write_raw_lines(&summary);
            RENDERED_DECK_FAILURE.store(true, Ordering::Relaxed);
        } else if deck.total_plans > 1 || warn_count > 0 || deck.completed_plans == 0 {
            let summary = format_execution_summary(counts, elapsed, warn_count, &[]);
            write_raw_lines(&summary);
        }
    }

    counts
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

/// Open a live span. Updates the active [`LiveDeck`] when present, or tracks a
/// standalone span for single-step commands (such as `image` or `package`).
pub fn open_span(verb: &str, target: &str) -> u64 {
    ensure_ticker();
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let now = Instant::now();
    let mut state = lock();
    let verb_clean = term::sanitize_single_line(verb);
    let target_clean = term::sanitize_single_line(target);

    if let Some(ref mut deck) = state.deck {
        let (plan_name, file_opt) = extract_plan_and_file(&target_clean);
        let base = canonical_plan(plan_name).to_string();
        match verb_clean.as_str() {
            "Fetching" | "Downloading" | "Verifying" | "Extracting" | "Submodules" => {
                deck.plan_starts.entry(base.clone()).or_insert(now);
                let worker = deck
                    .workers
                    .entry(base.clone())
                    .or_insert_with(|| ActiveWorker::new(base.clone(), PipelineNode::Fetch, now));
                worker.set_node(PipelineNode::Fetch, now);
                if let Some(f) = file_opt {
                    worker.fetch_detail = Some(f.to_string());
                }
            }
            "Preparing" | "Configuring" | "Compiling" | "Checking" | "Staging" | "Patching" => {
                deck.plan_starts.entry(base.clone()).or_insert(now);
                let worker = deck
                    .workers
                    .entry(base.clone())
                    .or_insert_with(|| ActiveWorker::new(base.clone(), PipelineNode::Build, now));
                worker.set_node(PipelineNode::Build, now);
                worker.substage = Some(stage_label(&verb_clean).to_string());
                worker.detail = None;
            }
            "Sealing" => {
                deck.plan_starts.entry(base.clone()).or_insert(now);
                let worker = deck
                    .workers
                    .entry(base.clone())
                    .or_insert_with(|| ActiveWorker::new(base.clone(), PipelineNode::Seal, now));
                worker.set_node(PipelineNode::Seal, now);
            }
            "Deploying" => {
                deck.plan_starts.entry(base.clone()).or_insert(now);
                let worker = deck
                    .workers
                    .entry(base.clone())
                    .or_insert_with(|| ActiveWorker::new(base.clone(), PipelineNode::Deploy, now));
                worker.set_node(PipelineNode::Deploy, now);
            }
            _ => {}
        }
    }

    state.spans.insert(
        id,
        StandaloneSpan {
            verb: verb_clean,
            target: target_clean,
            started_at: now,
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
    state.spans.remove(&id);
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
    let Some(item) = state.spans.get_mut(&id) else {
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
    if let Some(ref mut deck) = state.deck {
        let (plan_name, file_opt) = extract_plan_and_file(&item_clone.target);
        let base = canonical_plan(plan_name);
        if let Some(worker) = deck.workers.get_mut(base)
            && let Some(done) = item_clone.bytes_done
        {
            let file_label = file_opt.unwrap_or(&worker.name);
            let detail = match item_clone.bytes_total {
                Some(total) if total > 0 => format!(
                    "{file_label} {}/{}",
                    format_bytes(done),
                    format_bytes(total)
                ),
                _ => format!("{file_label} {}", format_bytes(done)),
            };
            worker.fetch_detail = Some(detail);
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

/// Print a persistent line above the live deck.
pub fn term_println(line: &str) {
    let mut state = lock();
    write_permanent_locked(&mut state, &[line.to_string()]);
}

/// Print a persistent fragment without a trailing newline (used for prompts).
pub fn term_print(text: &str) {
    let dynamic = live_deck_enabled();
    let mut state = lock();
    if dynamic {
        erase_locked(&mut state);
    }
    {
        let mut stderr = std::io::stderr().lock();
        let _ = stderr.write_all(text.as_bytes());
        let _ = stderr.flush();
    }
    if dynamic && !state.finished && (state.deck.is_some() || !state.spans.is_empty()) {
        state.last_draw = None;
        draw_locked(&mut state);
    }
}

/// Erase the live deck without ending the workflow.
pub fn clear() {
    let mut state = lock();
    erase_locked(&mut state);
}

/// Erase the live deck and stop redrawing until the next session/span starts.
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
    state.spans.clear();
    state.deck = None;
    DECK_ACTIVE.store(false, Ordering::Relaxed);
    state.last_render.clear();
}

fn redraw() {
    if !live_deck_enabled() {
        return;
    }
    let mut state = lock();
    if !state.finished && (state.deck.is_some() || !state.spans.is_empty()) {
        draw_locked(&mut state);
    }
}

fn write_raw_lines(lines: &[String]) {
    let mut stderr = std::io::stderr().lock();
    for line in lines {
        let _ = stderr.write_all(line.as_bytes());
        let _ = stderr.write_all(b"\n");
    }
    let _ = stderr.flush();
}

fn write_permanent_locked(state: &mut ProgressState, lines: &[String]) {
    let dynamic = live_deck_enabled();
    if dynamic {
        erase_locked(state);
    }
    write_raw_lines(lines);
    if dynamic && !state.finished && (state.deck.is_some() || !state.spans.is_empty()) {
        state.last_draw = None;
        draw_locked(state);
    }
}

fn erase_locked(state: &mut ProgressState) {
    if !state.drawn || !std::io::stderr().is_terminal() {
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
    if !live_deck_enabled() || state.finished {
        erase_locked(state);
        return;
    }

    if state.deck.is_none() && state.spans.is_empty() {
        erase_locked(state);
        return;
    }

    let now = Instant::now();
    if let Some(last) = state.last_draw
        && now.duration_since(last) < THROTTLE
    {
        return;
    }

    let width = term::safe_terminal_width();
    let max_height = (term::terminal_height() / 2).max(4);

    let lines = if let Some(ref deck) = state.deck {
        deck.render_lines(now, width, max_height)
    } else {
        state
            .spans
            .values()
            .take(max_height)
            .map(|span| span.render_line(now, width))
            .collect()
    };

    let joined = lines.join("\n");
    if state.drawn && joined == state.last_render {
        state.last_draw = Some(now);
        return;
    }

    erase_locked(state);
    if !lines.is_empty() {
        write_raw_lines(&lines);
        state.drawn = true;
        state.drawn_lines = lines.len();
        state.last_draw = Some(now);
        state.last_render = joined;
    }
}

fn stage_label(verb: &str) -> &str {
    match verb {
        "Fetching" => "fetch",
        "Downloading" | "Downloaded" => "download",
        "Verifying" => "verify",
        "Extracting" => "extract",
        "Patching" => "patch",
        "Preparing" => "prepare",
        "Configuring" => "configure",
        "Compiling" => "compile",
        "Checking" => "check",
        "Staging" => "staging",
        "Sealing" | "Packaging" => "seal",
        "Deploying" | "Installing" => "deploy",
        "Submodules" => "submodule",
        _ => "run",
    }
}

/// Remove the source URI's scheme and directory components for a compact label.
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

/// Emit a column-12 action record plus the structured tracing event for the file log.
#[macro_export]
macro_rules! cli_action {
    ($verb:expr, $($arg:tt)*) => {{
        tracing::info!(verb = %$verb, $($arg)*);
    }};
}

/// Open a tracing span that feeds the active live deck or standalone span row.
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

/// Print a `warning` line on the column-12 spine. Goes through tracing so file logs match.
#[macro_export]
macro_rules! cli_warn {
    ($($arg:tt)*) => {{
        tracing::warn!($($arg)*);
    }};
}

/// Print a raw CLI message to stderr without a verb prefix.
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

    #[test]
    fn source_label_strips_scheme_and_directory() {
        assert_eq!(
            source_label("https://example.com/releases/zlib-1.3.1.tar.gz"),
            "zlib-1.3.1.tar.gz"
        );
        assert_eq!(source_label("git+https://example.com/foo.git"), "foo");
    }

    #[test]
    fn live_deck_renders_priority_ordered_workers_and_plain_progress_without_waves() {
        let now = Instant::now();
        let mut deck = LiveDeck::new(7, false);
        deck.started_at = now - Duration::from_secs(72);
        deck.completed_plans = 3;

        let mut build_w = ActiveWorker::new("nghttp2".into(), PipelineNode::Build, now - Duration::from_secs(19));
        build_w.substage = Some("compile".into());
        build_w.detail = Some("[48/112] cc -O2 -c nghttp2_session.c".into());
        deck.workers.insert("nghttp2".into(), build_w);

        let mut fetch_w = ActiveWorker::new("ripgrep".into(), PipelineNode::Fetch, now - Duration::from_secs(3));
        fetch_w.fetch_detail = Some("ripgrep-14.1.1.tar.gz 3.8/5.4 MiB".into());
        deck.workers.insert("ripgrep".into(), fetch_w);

        let lines: Vec<String> = deck
            .render_lines(now, 120, 10)
            .into_iter()
            .map(|l| term::strip_ansi(&l))
            .collect();

        assert_eq!(lines.len(), 3);
        assert_eq!(
            lines[0],
            "build       nghttp2  00:19  compile [48/112] cc -O2 -c nghttp2_session.c"
        );
        assert_eq!(
            lines[1],
            "fetch       ripgrep  00:03  ripgrep-14.1.1.tar.gz 3.8/5.4 MiB"
        );
        assert_eq!(lines[2], "progress    3/7 plans  1m 12s");
    }

    #[test]
    fn live_deck_caps_height_and_folds_overflow_into_progress() {
        let now = Instant::now();
        let mut deck = LiveDeck::new(12, false);
        deck.started_at = now - Duration::from_secs(10);
        for i in 0..6 {
            let name = format!("pkg-{i}");
            deck.workers.insert(
                name.clone(),
                ActiveWorker::new(name, PipelineNode::Fetch, now),
            );
        }
        deck.workers.insert(
            "z-deploy".into(),
            ActiveWorker::new("z-deploy".into(), PipelineNode::Deploy, now),
        );

        let lines: Vec<String> = deck
            .render_lines(now, 100, 4)
            .into_iter()
            .map(|l| term::strip_ansi(&l))
            .collect();

        assert_eq!(lines.len(), 4);
        assert!(lines[0].starts_with("deploy      z-deploy"), "{lines:?}");
        assert!(lines[3].contains("+4 active"), "{lines:?}");
    }

    #[test]
    fn single_plan_deck_omits_progress_line() {
        let now = Instant::now();
        let mut deck = LiveDeck::new(1, false);
        deck.workers.insert(
            "hello".into(),
            ActiveWorker::new("hello".into(), PipelineNode::Build, now),
        );

        let lines: Vec<String> = deck
            .render_lines(now, 100, 10)
            .into_iter()
            .map(|l| term::strip_ansi(&l))
            .collect();

        assert_eq!(lines.len(), 1);
        assert!(lines[0].starts_with("build       hello"));
    }
}
