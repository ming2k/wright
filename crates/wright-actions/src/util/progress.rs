//! Single-line terminal progress and persistent-line coordination.
//!
//! Persistent history lines and the bottom progress row share one stderr
//! writer. Every permanent line is emitted through [`term_println`], which
//! erases the live row first (`\r\x1b[K`), writes the line plus `\n`, and
//! redraws the row only when work is still active. The progress row is always
//! exactly one terminal line, is truncated to the terminal width, and is
//! refreshed at most once every 50 ms.
//!
//! Non-TTY stderr (pipes, CI, cron) disables the dynamic row entirely: no
//! carriage returns and no erase sequences are emitted, only the persistent
//! lines.

use std::collections::{BTreeMap, HashSet};
use std::io::{IsTerminal, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use unicode_width::UnicodeWidthStr;

use crate::util::logging::{VERB_WIDTH, color_enabled, style, verb_style_code};
use crate::util::term;

/// Minimum interval between two progress redraws (20 FPS ceiling).
const THROTTLE: Duration = Duration::from_millis(50);
/// Preferred width of the bar itself, before terminal-width adaptation.
const BAR_WIDTH: usize = 20;
/// Maximum number of concurrent labels rendered on the single row.
const MAX_LABELS: usize = 6;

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
    last_draw: Option<Instant>,
    last_render: String,
}

static STATE: LazyLock<Mutex<ProgressState>> =
    LazyLock::new(|| Mutex::new(ProgressState::default()));
static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static TICKER: std::sync::Once = std::sync::Once::new();

fn lock() -> MutexGuard<'static, ProgressState> {
    STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn dynamic_enabled() -> bool {
    std::io::stderr().is_terminal()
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
                    if dynamic_enabled() && !state.finished && !state.active.is_empty() {
                        draw_locked(&mut state);
                    }
                }
            });
    });
}

/// Start a workflow progress session.
///
/// `total` is the number of scheduled tasks and `verb` is the aggregate
/// status word shown in the 12-column channel (normally `Building`).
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

    /// Mark one scheduled task complete. Safe to call after the session has
    /// ended (the guard may already have cleared the state).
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
        erase_locked(&mut state);
        state.active.clear();
        state.total = None;
        state.completed = 0;
        state.phase = None;
        state.finished = true;
        state.last_render.clear();
    }
}

/// Open a live span on the aggregate row. Returns the progress id used by
/// subsequent updates and [`close_span`].
pub fn open_span(verb: &str, target: &str) -> u64 {
    ensure_ticker();
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let mut state = lock();
    state.active.insert(
        id,
        ActiveItem {
            verb: term::sanitize_single_line(verb),
            target: term::sanitize_single_line(target),
            bytes_done: None,
            bytes_total: None,
        },
    );
    state.finished = false;
    drop(state);
    redraw();
    id
}

/// Remove a live span from the aggregate row.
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

/// Print a persistent line above the live row.
///
/// The row is erased before the line is written and redrawn afterwards when
/// work is still active. With non-TTY stderr this is a plain stderr write.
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

    if dynamic && !state.finished && !state.active.is_empty() {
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
    if dynamic && !state.finished && !state.active.is_empty() {
        draw_locked(&mut state);
    }
}

/// Erase the live row without ending the workflow.
pub fn clear() {
    let mut state = lock();
    erase_locked(&mut state);
}

/// Erase the live row and stop redrawing until the next session/span starts.
pub fn stop() {
    let mut state = lock();
    stop_locked(&mut state);
}

/// Best-effort stop from a panic hook. Uses `try_lock` so a panic while the
/// progress mutex is held cannot deadlock the hook.
pub fn stop_from_panic() {
    if let Ok(mut state) = STATE.try_lock() {
        stop_locked(&mut state);
    }
}

fn stop_locked(state: &mut ProgressState) {
    erase_locked(state);
    state.finished = true;
    state.active.clear();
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
    if !state.finished && !state.active.is_empty() {
        draw_locked(&mut state);
    }
}

fn erase_locked(state: &mut ProgressState) {
    if !state.drawn || !dynamic_enabled() {
        state.drawn = false;
        return;
    }
    let mut stderr = std::io::stderr().lock();
    let _ = stderr.write_all(b"\r\x1b[K");
    let _ = stderr.flush();
    state.drawn = false;
}

fn draw_locked(state: &mut ProgressState) {
    if !dynamic_enabled() || state.finished || state.active.is_empty() {
        erase_locked(state);
        return;
    }

    let now = Instant::now();
    if let Some(last) = state.last_draw
        && now.duration_since(last) < THROTTLE
    {
        return;
    }

    let line = render(state);
    if state.drawn && line == state.last_render {
        state.last_draw = Some(now);
        return;
    }

    let mut stderr = std::io::stderr().lock();
    let _ = stderr.write_all(b"\r\x1b[K");
    let _ = stderr.write_all(line.as_bytes());
    let _ = stderr.flush();

    state.drawn = true;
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

    // Source spans carry `filename (plan)`. Prefer the plan scope as the
    // label because the aggregate row is a package-level view.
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
/// source label (kept for callers that predate the aggregate row).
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

/// Emit a Cargo-style action line (e.g. `   Compiling linux-lts`) plus the
/// equivalent structured tracing event for the file log.
///
/// Usage: `cli_action!("Compiling", "{}", plan_name);`
#[macro_export]
macro_rules! cli_action {
    ($verb:expr, $($arg:tt)*) => {{
        tracing::info!(verb = %$verb, $($arg)*);
    }};
}

/// Open a tracing span that contributes to the single aggregate progress row.
///
/// The span emits the scrolling action line immediately and registers the
/// work item (`verb` + `target`) with the bottom row. When the span drops the
/// item disappears. The span must be bound by name and must not be entered.
///
/// Usage:
/// ```ignore
/// let _stage = cli_span!("Compiling", "{}", plan_name);
/// // ... do compile work
/// // span drops here, live label clears
/// ```
///
/// For byte-progress (HTTP downloads), record the size fields on the span:
/// ```ignore
/// let s = cli_span!("Fetching", "{}", filename);
/// s.record("bytes_total", &total);
/// s.record("bytes_done", &done);
/// ```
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
}
