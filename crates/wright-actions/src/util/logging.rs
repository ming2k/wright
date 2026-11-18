use crate::util::progress;
use crate::util::term;
use std::collections::HashMap;
use std::fmt;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use tracing::Subscriber;
use tracing::field::{Field, Visit};
use tracing::span;
use tracing_subscriber::Layer;
use tracing_subscriber::layer::Context;
use tracing_subscriber::prelude::*;
use tracing_subscriber::registry::LookupSpan;
use uuid::Uuid;

// ─── Color Support ─────────────────────────────────────────────────────────

/// User-selected color policy (`--color`).
#[derive(Copy, Clone, Debug, Eq, PartialEq, Default)]
pub enum ColorMode {
    /// Colour only when stderr is a TTY and `NO_COLOR` is unset.
    #[default]
    Auto,
    /// Force colour even on a non-TTY.
    Always,
    /// Never emit ANSI escapes.
    Never,
}

static COLOR_MODE: AtomicU8 = AtomicU8::new(0);

pub fn set_color_mode(mode: ColorMode) {
    COLOR_MODE.store(
        match mode {
            ColorMode::Auto => 0,
            ColorMode::Always => 1,
            ColorMode::Never => 2,
        },
        Ordering::Relaxed,
    );
}

/// Colors are enabled iff the selected policy permits it. `Auto` requires a
/// TTY and an unset `NO_COLOR` (see <https://no-color.org>).
pub fn color_enabled() -> bool {
    match COLOR_MODE.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => std::env::var_os("NO_COLOR").is_none() && term::is_stderr_tty(),
    }
}

static CLI_VERBOSE: AtomicU8 = AtomicU8::new(0);

/// Record the CLI verbosity for output-layout decisions (`-v` enables
/// hanging-indent wrapping of long action bodies).
pub fn set_verbose(level: u8) {
    CLI_VERBOSE.store(level, Ordering::Relaxed);
}

fn cli_verbose() -> u8 {
    CLI_VERBOSE.load(Ordering::Relaxed)
}

pub(crate) const ANSI_RESET: &str = "\x1b[0m";
pub(crate) const ANSI_BOLD: &str = "\x1b[1m";
pub(crate) const ANSI_DIM: &str = "\x1b[2m";
pub(crate) const ANSI_DIM_GREEN: &str = "\x1b[2;32m";
pub(crate) const ANSI_BOLD_CYAN: &str = "\x1b[1;36m";
pub(crate) const ANSI_BOLD_GREEN: &str = "\x1b[1;32m";
pub(crate) const ANSI_BOLD_YELLOW: &str = "\x1b[1;33m";
pub(crate) const ANSI_BOLD_RED: &str = "\x1b[1;31m";

/// Paint `text` with one of the basic ANSI 16-colour SGR codes.
pub(crate) fn style(text: &str, code: &str) -> String {
    style_with(text, code, color_enabled())
}

/// [`style`] with an explicit colour decision, for renderers that must be
/// testable independently of the process-global colour policy.
pub(crate) fn style_with(text: &str, code: &str, color: bool) -> String {
    if color {
        format!("{code}{text}{ANSI_RESET}")
    } else {
        text.to_string()
    }
}

/// Paint `text` after padding it to `width` visible cells.
///
/// Padding must happen before styling: ANSI escapes are not visible, so
/// `format!("{text:<width$}", style(text, code))` counts the escape bytes and
/// adds no spaces, merging the value into its key column.
pub(crate) fn style_padded(text: &str, width: usize, code: &str) -> String {
    style_padded_with(text, width, code, color_enabled())
}

/// [`style_padded`] with an explicit colour decision.
pub(crate) fn style_padded_with(text: &str, width: usize, code: &str, color: bool) -> String {
    style_with(&format!("{text:<width$}"), code, color)
}

/// Status-word colour category. Preparation/network/verification/removal is
/// bold cyan; build progression and success is bold green; terminal failures
/// are bold red.
pub(crate) fn verb_style_code(verb: &str) -> &'static str {
    match verb {
        "Fetching" | "Downloading" | "Downloaded" | "Verifying" | "Extracting" | "Patching"
        | "Updating" | "Removing" | "Cleaning" | "Purging" | "Checking" | "Linting"
        | "Submodules" => ANSI_BOLD_CYAN,
        "Failed" | "Aborted" => ANSI_BOLD_RED,
        _ => ANSI_BOLD_GREEN,
    }
}

/// Width of the right-aligned verb column. Matches Cargo (12).
pub const VERB_WIDTH: usize = 12;

/// Indentation for continuation lines under a verb header's message column:
/// the right-aligned verb column plus its separating space. Multi-line
/// reports (`Resolving dependencies`, `Summary`, `Timing`) prefix their rows
/// with it so the body aligns with the header message regardless of verb length.
pub fn continuation_indent() -> String {
    " ".repeat(VERB_WIDTH + 1)
}

/// Render a Cargo-style action line: `{verb:>12} {msg}`.
///
/// The status word is the only coloured element. The body is compacted
/// (local paths become `~/…` or cwd-relative), kept on one terminal line,
/// and continuation lines are hanging-indented by 13 spaces. In verbose mode
/// an over-long body wraps at word boundaries instead of being truncated.
pub fn format_action(verb: &str, msg: &str) -> String {
    let width = if term::is_stderr_tty() {
        term::safe_terminal_width()
    } else {
        usize::MAX
    };
    format_action_with_width(verb, msg, width)
}

/// Testable form of [`format_action`] with an explicit terminal width.
pub fn format_action_with_width(verb: &str, msg: &str, width: usize) -> String {
    let body =
        term::compact_paths_in_text(&term::sanitize_terminal_text(msg)).replace('\t', "    ");
    let mut lines: Vec<String> = body.lines().map(str::to_string).collect();
    if lines.is_empty() {
        lines.push(String::new());
    }

    if cli_verbose() > 0 && width != usize::MAX && lines.len() == 1 {
        let available = width.saturating_sub(VERB_WIDTH + 1);
        if available > 0 && term::visible_width(&lines[0]) > available {
            lines = wrap_words(&lines[0], available, width.saturating_sub(VERB_WIDTH + 1));
        }
    }

    let mut rendered = render_action_line(verb, &lines[0], width);
    for line in lines.iter().skip(1) {
        let indent = continuation_indent();
        let trimmed = line.trim_start();
        let already_indented = line.len().saturating_sub(trimmed.len()) > VERB_WIDTH;
        let plain = if already_indented {
            line.trim_end().to_string()
        } else {
            format!("{indent}{}", trimmed.trim_end())
        };
        rendered.push('\n');
        rendered.push_str(&truncate_plain(&plain, width));
    }
    rendered
}

fn render_action_line(verb: &str, body: &str, width: usize) -> String {
    let padded = format!("{:>width$}", verb, width = VERB_WIDTH);
    let plain = if body.is_empty() {
        padded.clone()
    } else {
        format!("{padded} {body}")
    };
    let plain = truncate_plain(&plain, width);

    if plain.starts_with(&padded) {
        format!(
            "{}{}",
            style(&padded, verb_style_code(verb)),
            &plain[padded.len()..]
        )
    } else {
        plain
    }
}

fn truncate_plain(text: &str, width: usize) -> String {
    if width == usize::MAX {
        text.to_string()
    } else {
        term::truncate_visible(text, width, "...")
    }
}

pub(crate) fn wrap_words(text: &str, first_width: usize, continuation_width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut limit = first_width;

    for word in text.split_whitespace() {
        let candidate_width = if current.is_empty() {
            term::visible_width(word)
        } else {
            term::visible_width(&current) + 1 + term::visible_width(word)
        };
        if candidate_width > limit && !current.is_empty() {
            lines.push(std::mem::take(&mut current));
            limit = continuation_width;
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// `warning: <msg>` with the prefix in bold yellow.
pub fn format_warn(msg: &str) -> String {
    fit_terminal_line(format!(
        "{} {}",
        style("warning:", ANSI_BOLD_YELLOW),
        term::sanitize_single_line(msg)
    ))
}

/// `error: <msg>` with the prefix in bold red.
pub fn format_error(msg: &str) -> String {
    fit_terminal_line(format_error_raw(msg))
}

/// Untruncated `error: <msg>` used while assembling a diagnostic block. The
/// block is truncated only after its full form has been captured for the file
/// log.
pub(crate) fn format_error_raw(msg: &str) -> String {
    format_error_raw_with(msg, color_enabled())
}

/// [`format_error_raw`] with an explicit colour decision.
pub(crate) fn format_error_raw_with(msg: &str, color: bool) -> String {
    format!(
        "{} {}",
        style_with("error:", ANSI_BOLD_RED, color),
        term::sanitize_single_line(msg)
    )
}

fn fit_terminal_line(line: String) -> String {
    if term::is_stderr_tty() && !line.contains('\n') && !line.contains("(see log:") {
        term::truncate_ansi(&line, term::safe_terminal_width(), "...")
    } else {
        line
    }
}

/// Today's rolling-daily file path for the wright log.
/// `tracing_appender::rolling::daily(dir, "wright.log")` writes to
/// `dir/wright.log.YYYY-MM-DD`.
pub fn today_log_path(logs_dir: &std::path::Path) -> std::path::PathBuf {
    let today = chrono::Local::now().format("%Y-%m-%d");
    logs_dir.join(format!("wright.log.{}", today))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::{Diagnostic, WrightError};
    use crate::util::diagnostic::{
        flatten_error_causes, format_batch_failure_report, format_failure_report,
    };

    #[test]
    fn padded_labels_pad_before_styling() {
        assert_eq!(
            term::strip_ansi(&style_padded("plans", 12, ANSI_DIM)),
            "plans       "
        );
        assert_eq!(
            term::visible_width(&style_padded("elapsed", 12, ANSI_DIM)),
            12
        );
    }

    // Stand-ins for database-style foreign errors whose Display nests the
    // source's text: "error returned from database: (code: 8) …".
    #[derive(Debug, thiserror::Error)]
    enum DbError {
        #[error("error returned from database: {0}")]
        Returned(#[source] DbFailure),
    }

    #[derive(Debug, thiserror::Error)]
    #[error("(code: 8) attempt to write a readonly database")]
    struct DbFailure;

    // Mirror of `WrightError::context` / `StateError::SqliteError` shapes.
    #[derive(Debug, thiserror::Error)]
    enum TestError {
        #[error("{msg}: {source}")]
        Context {
            msg: String,
            #[source]
            source: Box<dyn std::error::Error + Send + Sync>,
        },
        #[error("SQLite error: {0}")]
        Sqlite(#[from] DbError),
    }

    fn context(
        msg: &str,
        source: impl Into<Box<dyn std::error::Error + Send + Sync>>,
    ) -> TestError {
        TestError::Context {
            msg: msg.to_string(),
            source: source.into(),
        }
    }

    #[test]
    fn failure_report_layers_structured_chain_without_numbers() {
        // The readonly-database scenario: a `": "`-carrying database error message
        // must survive as whole entries, never split into fake causes.
        let err = context(
            "failed to begin delivery transaction",
            TestError::Sqlite(DbError::Returned(DbFailure)),
        );
        let path = std::path::PathBuf::from("/log");
        let lines = format_failure_report(&err, &path);
        let plain: Vec<String> = lines.iter().map(|l| term::strip_ansi(l)).collect();
        assert_eq!(plain.len(), 4, "lines: {plain:?}");
        assert!(
            plain[0].contains("error:")
                && plain[0].contains("failed to begin delivery transaction"),
            "headline: {}",
            plain[0]
        );
        assert!(!plain[0].contains("SQLite"), "headline: {}", plain[0]);
        assert_eq!(plain[1], "  error returned from database");
        assert_eq!(plain[2], "  (code: 8) attempt to write a readonly database");
        assert!(
            plain[3].starts_with("  help      see "),
            "help: {}",
            plain[3]
        );
        for line in &plain {
            assert!(
                !line.trim_start().starts_with("0:") && !line.trim_start().starts_with("1:"),
                "cause entries are never numbered: {line}"
            );
        }
    }

    #[test]
    fn failure_report_skips_transparent_wrappers() {
        // `#[error(transparent)] Model(#[from] ModelError)` adds no text of
        // its own; the ModelError label is dropped too.
        let err = WrightError::Model(wright_model::ModelError::ValidationError(
            "bad version spec".to_string(),
        ));
        let path = std::path::PathBuf::from("/log");
        let lines = format_failure_report(&err, &path);
        assert_eq!(lines.len(), 2, "lines: {lines:?}");
        assert!(
            lines[0].contains("bad version spec"),
            "headline: {}",
            lines[0]
        );
        assert!(
            !lines[0].contains("validation error"),
            "headline: {}",
            lines[0]
        );
    }

    #[test]
    fn failure_report_never_splits_flattened_nodes() {
        // A legacy string-flattened error is shown whole: one headline, no
        // invented causes, mid-string labels untouched.
        let err = WrightError::ForgeError(
            "task 'b' failed: forge error: error returned from database: (code: 8) attempt to write a readonly database".to_string(),
        );
        let path = std::path::PathBuf::from("/log");
        let lines = format_failure_report(&err, &path);
        assert_eq!(lines.len(), 2, "lines: {lines:?}");
        assert!(
            lines[0].contains(
                "task 'b' failed: forge error: error returned from database: (code: 8) attempt to write a readonly database"
            ),
            "headline: {}",
            lines[0]
        );
    }

    #[test]
    fn failure_report_keeps_multiline_cause_alignment() {
        #[derive(Debug, thiserror::Error)]
        #[error("TOML parse error at line 3, column 5\n  |\n3 | bad = [\n  |     ^")]
        struct TomlLike;

        let err = context("failed to parse plan file", TomlLike);
        let path = std::path::PathBuf::from("/log");
        let lines = format_failure_report(&err, &path);
        let plain: Vec<String> = lines.iter().map(|l| term::strip_ansi(l)).collect();
        let expected: Vec<String> = [
            "error: failed to parse plan file",
            "  TOML parse error at line 3, column 5",
            "    |",
            "  3 | bad = [",
            "    |     ^",
            "  help      see /log for the full trace.",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert!(
            plain[0].contains("error:") && plain[0].contains("failed to parse plan file"),
            "headline: {}",
            plain[0]
        );
        assert_eq!(&plain[1..], &expected[1..]);
    }

    #[test]
    fn flatten_error_causes_rejoins_chain_nodes() {
        let flat = WrightError::ForgeError(
            "stage 'compile' failed with exit code 1 (see log: /tmp/compile.log)".to_string(),
        );
        assert_eq!(
            flatten_error_causes(&flat),
            "stage 'compile' failed with exit code 1 (see log: /tmp/compile.log)"
        );

        let layered = context(
            "failed to begin delivery transaction",
            TestError::Sqlite(DbError::Returned(DbFailure)),
        );
        assert_eq!(
            flatten_error_causes(&layered),
            "failed to begin delivery transaction: error returned from database: \
             (code: 8) attempt to write a readonly database"
        );
    }

    #[test]
    fn batch_failure_report_nests_each_tasks_causes() {
        use crate::error::{BatchFailures, TaskFailure};
        let batch = BatchFailures {
            batch_num: 1,
            total_batches: 2,
            failures: vec![
                TaskFailure::failed(
                    "igc",
                    WrightError::diagnostic(
                        Diagnostic::new("failed to build package `igc` in phase `compile`")
                            .note("stage 'compile' failed with exit code 1")
                            .log("/tmp/compile.log"),
                    ),
                ),
                TaskFailure::panicked("neenee", WrightError::ForgeError("task panicked".into())),
            ],
        };
        let path = std::path::PathBuf::from("/log");
        let lines = format_batch_failure_report(&batch, &path);
        let plain: Vec<String> = lines.iter().map(|l| term::strip_ansi(l)).collect();
        assert!(plain[0].contains("2 tasks failed in batch 1/2"));
        assert!(plain.iter().any(|line| line == "  task 'igc' failed"));
        assert!(
            plain
                .iter()
                .any(|line| line.contains("failed to build package `igc`")),
            "lines: {plain:?}"
        );
        assert!(
            plain
                .iter()
                .any(|line| line.contains("stage 'compile' failed with exit code 1")),
            "lines: {plain:?}"
        );
        assert!(plain.iter().any(|line| line == "  task 'neenee' panicked"));
        assert!(plain.iter().any(|line| line.contains("task panicked")));
        assert!(
            plain
                .iter()
                .any(|line| line.starts_with("  help      see "))
        );
    }

    #[test]
    fn action_line_has_twelve_column_verb_and_hanging_indent() {
        let line = format_action_with_width("Compiling", "zlib v1.3.1", 80);
        assert!(line.starts_with("   Compiling zlib v1.3.1"), "line: {line}");

        let multiline = format_action_with_width("Verifying", "one\n  two\nthree", 80);
        let lines: Vec<&str> = multiline.lines().collect();
        assert_eq!(lines.len(), 3, "lines: {lines:?}");
        assert!(
            lines[0].starts_with("   Verifying one"),
            "line: {}",
            lines[0]
        );
        assert_eq!(lines[1], "             two");
        assert_eq!(lines[2], "             three");
    }

    #[test]
    fn action_line_truncates_at_terminal_width() {
        let line = format_action_with_width(
            "Packaging",
            "zlib v1.3.1 -> zlib-1.3.1-1-x86_64.pkg.tar.zst",
            40,
        );
        assert!(term::visible_width(&line) <= 40, "line: {line}");
        assert!(line.ends_with("..."), "line: {line}");
    }

    #[test]
    fn status_word_categories_use_basic_ansi_colours() {
        assert_eq!(verb_style_code("Fetching"), ANSI_BOLD_CYAN);
        assert_eq!(verb_style_code("Compiling"), ANSI_BOLD_GREEN);
        assert_eq!(verb_style_code("Finished"), ANSI_BOLD_GREEN);
        assert_eq!(verb_style_code("Failed"), ANSI_BOLD_RED);
    }

    #[test]
    fn integrity_failure_uses_location_and_help_panel() {
        let err = WrightError::diagnostic(
            Diagnostic::new("failed to verify integrity of `openssl-3.3.2.tar.gz`")
                .location("/var/cache/pkg/sources/openssl-3.3.2.tar.gz")
                .note("expected: e3b0")
                .note("  actual: 8f43")
                .help("try running `wright clean --sources` to re-fetch corrupted archives"),
        );
        let path = std::path::PathBuf::from("/log");
        let lines = format_failure_report(&err, &path);
        let plain: Vec<String> = lines.iter().map(|l| term::strip_ansi(l)).collect();
        assert_eq!(
            plain[0],
            "error: failed to verify integrity of `openssl-3.3.2.tar.gz`"
        );
        assert_eq!(
            plain[1],
            "  location  /var/cache/pkg/sources/openssl-3.3.2.tar.gz"
        );
        assert_eq!(plain[2], "  expected  e3b0");
        assert_eq!(plain[3], "  actual    8f43");
        assert!(
            plain[4].contains("wright clean --sources"),
            "help: {}",
            plain[4]
        );
    }

    #[test]
    fn build_failure_reads_the_stage_log_tail() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("compile.log");
        std::fs::write(
            &log,
            "=== Stage: compile ===\n--- stdout ---\n[ 45%] Building CXX object\n\
             /build/src/Compression.cpp:24:10: fatal error: zlib.h: No such file\n\
             compilation terminated.\n",
        )
        .unwrap();
        let err = WrightError::diagnostic(
            Diagnostic::new("failed to build package `badcompile` in phase `compile`")
                .note("stage 'compile' failed with exit code 1")
                .log(&log)
                .help("rerun with `-v` to inspect the full build interactively"),
        );
        let lines = format_failure_report(&err, &std::path::PathBuf::from("/log"));
        let plain: Vec<String> = lines.iter().map(|l| term::strip_ansi(l)).collect();
        let joined = plain.join("\n");
        assert!(
            joined.contains("    [ 45%] Building CXX object"),
            "{joined}"
        );
        assert!(joined.contains("fatal error: zlib.h"), "{joined}");
        assert!(joined.contains("  log       "), "{joined}");
    }
}

// ─── Trace ID Management ───────────────────────────────────────────────────

pub fn init_trace_id() -> String {
    Uuid::new_v4().to_string()
}

// ─── CLI Output Layer ──────────────────────────────────────────────────────

static SUPPRESS_CLI: AtomicBool = AtomicBool::new(false);

/// Number of WARN events shown on the CLI during this command run. Used to
/// qualify the terminal `Finished` line so a warning mid-run doesn't leave
/// the user guessing whether it mattered.
static CLI_WARN_COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Warnings displayed so far in this command run.
pub fn cli_warn_count() -> usize {
    CLI_WARN_COUNT.load(Ordering::Relaxed)
}

/// Silence ALL CLI-layer output. Use this on the terminal-failure path
/// after `progress::clear()` so in-flight cleanup-path tracing events can't
/// race with the multi-line failure block we're about to print.
///
/// File-layer logging is unaffected.
pub fn suppress_cli_output() {
    SUPPRESS_CLI.store(true, Ordering::Relaxed);
}

/// Tracing layer that renders events as Cargo-style action lines.
///
/// Convention: an INFO event emits CLI output iff it carries a `verb` field.
/// Events without `verb` go to the file log only — this forces deliberate
/// opt-in for anything user-facing.
///
/// WARN events always emit. ERROR events without a `verb` emit only when
/// `finding = true` (the immediate per-task notice); fatal errors return
/// through `util::diagnostic::report_fatal_error`.
pub struct CliOutputLayer;

impl Default for CliOutputLayer {
    fn default() -> Self {
        Self::new()
    }
}

impl CliOutputLayer {
    pub fn new() -> Self {
        Self
    }
}

impl<S> Layer<S> for CliOutputLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_event(&self, event: &tracing::Event<'_>, _ctx: Context<'_, S>) {
        if SUPPRESS_CLI.load(Ordering::Relaxed) {
            return;
        }
        let level = *event.metadata().level();
        if level == tracing::Level::WARN {
            CLI_WARN_COUNT.fetch_add(1, Ordering::Relaxed);
        }

        let mut v = FieldExtractor::default();
        event.record(&mut v);

        let msg = v.msg.unwrap_or_default();
        // For ERROR/WARN levels, fold the `error = %e` field into the body
        // so users actually see the cause; otherwise it disappears into
        // the structured log file.
        let body = match (msg.as_str(), v.error.as_deref()) {
            ("", Some(err)) => err.to_string(),
            (m, Some(err)) if !m.is_empty() && m != err => format!("{}: {}", m, err),
            (m, _) => m.to_string(),
        };
        // When `verb` is present it always wins — `format_action` already
        // colors `Failed`/`Aborted` red, so an ERROR-level event with a
        // verb renders as a Cargo-style action line, not as `error: …`.
        // When a multi-line `Executing` viewport is active in non-verbose
        // mode, stage initiation verbs are rendered inside the viewport
        // rather than as scrolling 12-column lines (ADR-0061).
        let line = if let Some(verb) = v.verb.as_deref() {
            if level == tracing::Level::INFO
                && cli_verbose() == 0
                && crate::util::progress::is_viewport_active()
            {
                None
            } else {
                Some(format_action(verb, &body))
            }
        } else {
            match level {
                // Only the immediate per-task finding is allowed to use the
                // one-line ERROR renderer. Fatal errors must return through
                // `report_fatal_error`; any other ERROR event is file-log only.
                tracing::Level::ERROR if v.finding => Some(format_error(&body)),
                tracing::Level::WARN => Some(format_warn(&body)),
                _ => None,
            }
        };

        if let Some(line) = line
            && !line.trim().is_empty()
        {
            crate::util::progress::term_println(&line);
        }
    }
}

#[derive(Default)]
struct FieldExtractor {
    msg: Option<String>,
    verb: Option<String>,
    error: Option<String>,
    finding: bool,
}

impl Visit for FieldExtractor {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        let s = format!("{:?}", value);
        match field.name() {
            "message" => self.msg = Some(s),
            "verb" => self.verb = Some(strip_quotes(&s)),
            "error" => self.error = Some(strip_quotes(&s)),
            _ => {}
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "message" => self.msg = Some(value.to_string()),
            "verb" => self.verb = Some(value.to_string()),
            "error" => self.error = Some(value.to_string()),
            _ => {}
        }
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        if field.name() == "finding" {
            self.finding = value;
        }
    }
}

fn strip_quotes(s: &str) -> String {
    s.strip_prefix('"')
        .and_then(|t| t.strip_suffix('"'))
        .map(|t| t.to_string())
        .unwrap_or_else(|| s.to_string())
}

// ─── Progress Layer ────────────────────────────────────────────────────────

/// Tracing layer that feeds open spans into the single aggregate progress
/// row. Each span carrying a `verb` field registers a live label (`target`)
/// with [`crate::util::progress`]; the label disappears on span close.
///
/// The row itself is never multi-line: concurrent spans are summarized as
/// `pkg(stage), pkg(stage)` on one terminal line, with the bar and counts.
///
/// Span field conventions:
///   - `verb`         (required for display): action verb (e.g. `Compiling`)
///   - `target`       (optional): what the work is on
///   - `bytes_done`   (optional): downloaded/processed bytes
///   - `bytes_total`  (optional): total bytes
pub struct ProgressLayer {
    spans: Mutex<HashMap<span::Id, u64>>,
}

impl ProgressLayer {
    pub fn new() -> Self {
        Self {
            spans: Mutex::new(HashMap::new()),
        }
    }
}

impl Default for ProgressLayer {
    fn default() -> Self {
        Self::new()
    }
}

impl<S> Layer<S> for ProgressLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_new_span(&self, attrs: &span::Attributes<'_>, id: &span::Id, _ctx: Context<'_, S>) {
        if SUPPRESS_CLI.load(Ordering::Relaxed) {
            return;
        }
        let mut v = SpanFieldExtractor::default();
        attrs.record(&mut v);
        let Some(verb) = v.verb else { return };
        let target = v.target.unwrap_or_default();

        let progress_id = progress::open_span(&verb, &target);
        self.spans
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(id.clone(), progress_id);
    }

    fn on_record(&self, id: &span::Id, values: &span::Record<'_>, _ctx: Context<'_, S>) {
        let mut v = SpanFieldExtractor::default();
        values.record(&mut v);

        let progress_id = self
            .spans
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(id)
            .copied();
        if let Some(progress_id) = progress_id {
            progress::update_span(progress_id, v.target, v.bytes_done, v.bytes_total);
        }
    }

    fn on_close(&self, id: span::Id, _ctx: Context<'_, S>) {
        let progress_id = self
            .spans
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&id);
        if let Some(progress_id) = progress_id {
            progress::close_span(progress_id);
        }
    }
}

#[derive(Default)]
struct SpanFieldExtractor {
    verb: Option<String>,
    target: Option<String>,
    bytes_done: Option<u64>,
    bytes_total: Option<u64>,
}

impl Visit for SpanFieldExtractor {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        let s = format!("{:?}", value);
        match field.name() {
            "verb" => self.verb = Some(strip_quotes(&s)),
            "target" => self.target = Some(strip_quotes(&s)),
            _ => {}
        }
    }
    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "verb" => self.verb = Some(value.to_string()),
            "target" => self.target = Some(value.to_string()),
            _ => {}
        }
    }
    fn record_u64(&mut self, field: &Field, value: u64) {
        match field.name() {
            "bytes_done" => self.bytes_done = Some(value),
            "bytes_total" => self.bytes_total = Some(value),
            _ => {}
        }
    }
    fn record_i64(&mut self, field: &Field, value: i64) {
        if value >= 0 {
            self.record_u64(field, value as u64);
        }
    }
}

// ─── Subscriber Initialization ─────────────────────────────────────────────

pub fn init_logging(
    log_dir: &std::path::Path,
    cli_filter: tracing_subscriber::EnvFilter,
) -> tracing_appender::non_blocking::WorkerGuard {
    let _ = std::fs::create_dir_all(log_dir);
    crate::util::fs::ensure_public_tree(log_dir, None).ok();

    // Pre-create/relax today's log file with world-readable permissions (INV-PERM-01)
    let today_path = today_log_path(log_dir);
    if let Ok(f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&today_path)
    {
        drop(f);
        crate::util::fs::relax_file_permissions(&today_path, crate::util::fs::FILE_PUBLIC_MODE);
    }

    // Also relax any existing daily logs in log_dir if permitted
    if let Ok(entries) = std::fs::read_dir(log_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if let Some(name) = p.file_name().and_then(|n| n.to_str())
                && name.starts_with("wright.log")
            {
                crate::util::fs::relax_file_permissions(&p, crate::util::fs::FILE_PUBLIC_MODE);
            }
        }
    }

    // 1. File handler — structured JSON for diagnostics. DEBUG by default,
    //    overridable via WRIGHT_LOG.
    let file_appender = tracing_appender::rolling::daily(log_dir, "wright.log");
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);

    let file_filter = tracing_subscriber::EnvFilter::try_from_env("WRIGHT_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("debug"));

    let file_layer = tracing_subscriber::fmt::layer()
        .json()
        .with_timer(tracing_subscriber::fmt::time::UtcTime::rfc_3339())
        .with_current_span(true)
        .with_span_list(false)
        .with_writer(non_blocking)
        .flatten_event(true)
        .with_filter(file_filter);

    // 2. CLI scrolling output — Cargo-style verb lines for one-shot events.
    //    Filtered by -v/-vv/--quiet.
    let cli_layer = CliOutputLayer::new().with_filter(cli_filter.clone());

    // 3. Aggregate progress row — open spans carrying `verb` contribute a
    //    label to the single bottom line. Same filter (so --quiet hides the
    //    live display too).
    let progress_layer = ProgressLayer::new().with_filter(cli_filter);

    tracing_subscriber::registry()
        .with(file_layer)
        .with(cli_layer)
        .with(progress_layer)
        .init();

    guard
}
