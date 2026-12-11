//! Typed diagnostic rendering and the single fatal-error boundary (ADR-0060, ADR-0068).
//!
//! Commands return `Result`; the binary entry point calls
//! [`report_fatal_error`]. Rendering consumes [`Diagnostic`] fields directly
//! and uses clean 0/2-space indentation aligned to the column-12 spine without
//! `-->`, `|`, or `=` gutters so terminal output and build log tails remain
//! cleanly copy-pasteable.

use std::error::Error;
use std::path::{Path, PathBuf};

use wright_model::diagnostic::Diagnostic;

use crate::error::{BatchFailures, DiagnosticError, WrightError};
use crate::util::logging::{
    ANSI_BOLD, ANSI_DIM, color_enabled, format_error_raw_with, style_padded_with, style_with,
    suppress_cli_output, wrap_words,
};
use crate::util::progress;
use crate::util::term;

/// Structured drill-down extracted from a failed task for inline rendering
/// in the append-only ledger (ADR-0068). Preserves every typed diagnostic
/// field (`location`, `expected`/`actual` notes, stage log tail, `log_path`,
/// `help`) so source integrity or network failures never lose actionable data.
#[derive(Debug, Clone, Default)]
pub struct StageFailureDrilldown {
    pub summary_line: String,
    pub location: Option<PathBuf>,
    pub notes: Vec<String>,
    pub tail_lines: Vec<String>,
    pub log_path: Option<PathBuf>,
    pub help: Option<String>,
}

/// Extract inline drill-down details from a task error for the ledger.
pub fn extract_stage_failure_drilldown(err: &(dyn Error + 'static)) -> StageFailureDrilldown {
    let diagnostic = diagnostic_from_error(err);
    let stage_note = diagnostic
        .notes
        .iter()
        .find(|n| n.contains("failed with exit code") || n.contains("exited with code"))
        .cloned();
    let summary_line = stage_note
        .clone()
        .unwrap_or_else(|| diagnostic.headline.clone());
    let mut notes = Vec::new();
    if stage_note.is_some() && !diagnostic.headline.is_empty() && diagnostic.headline != summary_line
    {
        let headline = term::sanitize_single_line(&diagnostic.headline);
        if !headline.starts_with("failed to build package") {
            notes.push(headline);
        }
    }
    for note in &diagnostic.notes {
        if stage_note.as_deref() == Some(note.as_str()) {
            continue;
        }
        let clean = term::sanitize_terminal_text(note).replace('\t', "    ");
        if !clean.trim().is_empty() {
            notes.push(clean);
        }
    }
    let tail_lines = diagnostic
        .log_path
        .as_deref()
        .map(|path| tail_lines(path, 12))
        .unwrap_or_default();
    StageFailureDrilldown {
        summary_line: term::sanitize_single_line(&summary_line),
        location: diagnostic.location,
        notes,
        tail_lines,
        log_path: diagnostic.log_path,
        help: diagnostic.help.map(|h| term::sanitize_single_line(&h)),
    }
}

/// Render the attached 2-space column-12 detail rows for a [`StageFailureDrilldown`].
pub(crate) fn format_drilldown_details(drilldown: &StageFailureDrilldown) -> Vec<String> {
    let options = RenderOptions::terminal();
    let mut lines = Vec::new();

    if let Some(ref location) = drilldown.location {
        push_labeled(
            &mut lines,
            "location",
            &term::sanitize_single_line(&location.display().to_string()),
            options,
        );
    }

    for note in &drilldown.notes {
        for line in note.lines() {
            let trimmed = line.trim_start();
            if let Some(rest) = trimmed.strip_prefix("expected:") {
                push_labeled(&mut lines, "expected", rest.trim(), options);
            } else if let Some(rest) = trimmed.strip_prefix("actual:") {
                push_labeled(&mut lines, "actual", rest.trim(), options);
            } else {
                let row = format!("  {line}");
                lines.push(match options.width {
                    Some(w) => term::truncate_ansi(&row, w, "..."),
                    None => row,
                });
            }
        }
    }

    for tail_line in &drilldown.tail_lines {
        let row = format!("  {tail_line}");
        lines.push(match options.width {
            Some(w) => term::truncate_ansi(&row, w, "..."),
            None => row,
        });
    }

    if let Some(ref log_path) = drilldown.log_path {
        push_labeled(
            &mut lines,
            "log",
            &term::sanitize_single_line(&log_path.display().to_string()),
            options,
        );
    }

    if let Some(ref help) = drilldown.help {
        push_labeled(&mut lines, "help", help, options);
    }

    lines
}

/// Width and colour decisions for one diagnostic render.
///
/// Rendering must not read process-global TTY/colour state when the result is
/// asserted in tests: a piped test harness and an interactive terminal take
/// different paths. The public entry points build [`RenderOptions::terminal`];
/// tests pin both fields.
#[derive(Clone, Copy, Debug)]
struct RenderOptions {
    /// `Some(width)` bounds every row to that many visible cells; `None` is
    /// unbounded (non-TTY output).
    width: Option<usize>,
    color: bool,
}

impl RenderOptions {
    fn terminal() -> Self {
        Self {
            width: term::is_stderr_tty().then(term::safe_terminal_width),
            color: color_enabled(),
        }
    }

    #[cfg(test)]
    fn fixed(width: Option<usize>, color: bool) -> Self {
        Self { width, color }
    }

    /// Reserve `indent` columns for a caller that prefixes every row.
    fn narrowed(self, indent: usize) -> Self {
        Self {
            width: self.width.map(|width| width.saturating_sub(indent).max(1)),
            color: self.color,
        }
    }
}

/// Render a fatal error chain. A [`DiagnosticError`] anywhere in the chain
/// contributes its typed location, notes, log, and help; the chain's first
/// message remains the headline.
pub fn format_failure_report(err: &(dyn Error + 'static), log_path: &Path) -> Vec<String> {
    let options = RenderOptions::terminal();
    format_failure_report_with(err, log_path, options)
}

fn format_failure_report_with(
    err: &(dyn Error + 'static),
    log_path: &Path,
    options: RenderOptions,
) -> Vec<String> {
    fit_report(format_failure_report_body(err, log_path, options), options)
}

fn format_failure_report_body(
    err: &(dyn Error + 'static),
    log_path: &Path,
    options: RenderOptions,
) -> Vec<String> {
    let diagnostic = diagnostic_from_error(err);
    format_diagnostic_body(&diagnostic, Some(log_path), options)
}

/// Render the settlement report for a batch with more than one failed task.
///
/// Each task keeps its own typed block, including location, notes, log tail,
/// and help, indented cleanly under the task headline without gutter symbols.
pub fn format_batch_failure_report(failures: &BatchFailures, log_path: &Path) -> Vec<String> {
    let options = RenderOptions::terminal();
    fit_report(
        format_batch_failure_report_body(failures, log_path, options),
        options,
    )
}

fn format_batch_failure_report_body(
    failures: &BatchFailures,
    log_path: &Path,
    options: RenderOptions,
) -> Vec<String> {
    let mut lines = vec![format_error_raw_with(&failures.to_string(), options.color)];

    for failure in &failures.failures {
        lines.push(format!(
            "  {}",
            style_with(
                &term::sanitize_single_line(&failure.headline()),
                ANSI_BOLD,
                options.color
            )
        ));
        let task = diagnostic_from_error(&failure.error);
        for line in format_diagnostic_body(&task, None, options.narrowed(4)) {
            lines.push(format!("    {line}"));
        }
    }

    push_labeled(
        &mut lines,
        "help",
        &format!(
            "see {} for the full trace.",
            term::sanitize_single_line(&crate::util::compact_path(&log_path.display().to_string()))
        ),
        options,
    );
    lines
}

/// Width of the dim key column in a gutterless diagnostic row.
const LABEL_WIDTH: usize = 10;

/// Render a dim key padded to [`LABEL_WIDTH`] *before* styling.
///
/// Padding after styling would count the ANSI escape bytes as visible width,
/// so `{:<10}` would add no spaces and the value would run into the key
/// (`helpsee …`).
fn label(text: &str, color: bool) -> String {
    style_padded_with(text, LABEL_WIDTH, ANSI_DIM, color)
}

/// Push one `key  value` row, wrapping the value at the render width.
///
/// Continuation lines align under the value column. Values are sanitized
/// plain text, so wrapping never splits an ANSI escape sequence.
fn push_labeled(lines: &mut Vec<String>, key: &str, value: &str, options: RenderOptions) {
    let Some(width) = options.width else {
        lines.push(format!("  {}{}", label(key, options.color), value));
        return;
    };

    let budget = width.saturating_sub(2 + LABEL_WIDTH).max(1);
    for (index, chunk) in wrap_value(value, budget).into_iter().enumerate() {
        if index == 0 {
            lines.push(format!("  {}{}", label(key, options.color), chunk));
        } else {
            lines.push(format!("{}{}", " ".repeat(2 + LABEL_WIDTH), chunk));
        }
    }
}

/// Word-wrap `value` to `width` cells, hard-splitting words (hashes, long
/// paths) that cannot fit on a line by themselves.
fn wrap_value(value: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    for chunk in wrap_words(value, width, width) {
        if term::visible_width(&chunk) <= width {
            out.push(chunk);
            continue;
        }
        let mut rest = chunk.as_str();
        while term::visible_width(rest) > width {
            let head = term::take_width(rest, width);
            rest = &rest[head.len()..];
            out.push(head);
        }
        if !rest.is_empty() {
            out.push(rest.to_string());
        }
    }
    out
}

/// Render a diagnostic block. `daily_log` is the fallback "full trace" path;
/// pass `None` before logging is initialized.
pub fn format_diagnostic(diagnostic: &Diagnostic, daily_log: Option<&Path>) -> Vec<String> {
    let options = RenderOptions::terminal();
    fit_report(
        format_diagnostic_body(diagnostic, daily_log, options),
        options,
    )
}

fn format_diagnostic_body(
    diagnostic: &Diagnostic,
    daily_log: Option<&Path>,
    options: RenderOptions,
) -> Vec<String> {
    let tail = diagnostic
        .log_path
        .as_deref()
        .map(|path| tail_lines(path, 20))
        .unwrap_or_default();

    let headline_text = term::sanitize_terminal_text(&diagnostic.headline);
    let mut headline_lines = headline_text.lines().filter(|line| !line.trim().is_empty());
    let headline = headline_lines.next().unwrap_or("command failed");
    let mut notes: Vec<String> = headline_lines
        .map(|line| line.trim_end().replace('\t', "    "))
        .collect();
    notes.extend(
        diagnostic
            .notes
            .iter()
            .map(|note| term::sanitize_terminal_text(note).replace('\t', "    "))
            .filter(|note| !note.is_empty()),
    );

    let mut lines = vec![format_error_raw_with(headline, options.color)];

    if let Some(location) = &diagnostic.location {
        push_labeled(
            &mut lines,
            "location",
            &term::sanitize_single_line(&location.display().to_string()),
            options,
        );
    }

    for note in &notes {
        for line in note.lines() {
            let trimmed = line.trim_start();
            if let Some(rest) = trimmed.strip_prefix("expected:") {
                push_labeled(&mut lines, "expected", rest.trim(), options);
            } else if let Some(rest) = trimmed.strip_prefix("actual:") {
                push_labeled(&mut lines, "actual", rest.trim(), options);
            } else {
                lines.push(format!("  {line}"));
            }
        }
    }

    if !tail.is_empty() {
        for line in &tail {
            lines.push(format!("  {line}"));
        }
    }

    if let Some(log_path) = &diagnostic.log_path {
        push_labeled(
            &mut lines,
            "log",
            &term::sanitize_single_line(&log_path.display().to_string()),
            options,
        );
    }

    if let Some(help) = &diagnostic.help {
        push_labeled(
            &mut lines,
            "help",
            &term::sanitize_single_line(help),
            options,
        );
    } else if let Some(daily_log) = daily_log {
        push_labeled(
            &mut lines,
            "help",
            &format!(
                "see {} for the full trace.",
                term::sanitize_single_line(&crate::util::compact_path(
                    &daily_log.display().to_string()
                ))
            ),
            options,
        );
    }

    lines
}

/// Print a diagnostic before the tracing/logging stack exists.
pub fn report_bootstrap_error(diagnostic: &Diagnostic) {
    for line in format_diagnostic(diagnostic, None) {
        progress::term_println(&line);
    }
}

/// The single fatal-error boundary used by the binary entry point.
pub fn report_fatal_error(err: &WrightError, log_path: &Path) {
    let deck_already_rendered = progress::has_rendered_deck_failure();
    progress::clear();
    progress::stop();
    suppress_cli_output();

    // The file log must not depend on the caller's terminal width: render an
    // unbounded, uncoloured copy first, then a terminal-shaped copy for
    // display. Both preserve every typed field; only the display copy wraps.
    let log_options = RenderOptions {
        width: None,
        color: false,
    };
    let log_body = match err {
        WrightError::BatchFailures(failures) => {
            format_batch_failure_report_body(failures, log_path, log_options)
        }
        _ => format_failure_report_body(err, log_path, log_options),
    };
    let plain = log_body.join("\n");
    tracing::error!(
        event = "command.diagnostic",
        diagnostic = %plain,
        "fatal diagnostic"
    );

    let display_options = RenderOptions::terminal();
    let display_body = match err {
        WrightError::BatchFailures(failures) => {
            format_batch_failure_report_body(failures, log_path, display_options)
        }
        _ => format_failure_report_body(err, log_path, display_options),
    };

    // When the live deck already settled the inline failure drill-down and
    // closing `failed` summary into scrollback, avoid dumping a duplicate block.
    if !deck_already_rendered {
        for line in fit_report(display_body, display_options) {
            progress::term_println(&line);
        }
    }
}

/// Build a panic diagnostic without touching the progress lock (a panic may
/// have happened while that lock was held).
pub fn format_panic_report(
    payload: &(dyn std::any::Any + Send),
    location: Option<&std::panic::Location<'_>>,
) -> Vec<String> {
    let message = payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "non-string panic payload".to_string());

    let mut diagnostic = Diagnostic::new(format!("internal error: {message}"))
        .help("rerun with `-v` and report this diagnostic with the trace log");
    if let Some(location) = location {
        diagnostic = diagnostic.note(format!(
            "at {}:{}:{}",
            location.file(),
            location.line(),
            location.column()
        ));
    }
    format_diagnostic(&diagnostic, None)
}

/// Flatten an error's chain into a single line. Used only for the immediate
/// per-task notice while batch siblings are still running.
pub fn flatten_error_causes(err: &(dyn Error + 'static)) -> String {
    error_chain_messages(err).join(": ")
}

/// Emit the immediate one-line notice for a task that failed while batch
/// siblings are still running. The terminal settlement report follows once
/// the batch drains.
pub fn report_task_failure(task: &str, panicked: bool, error: &(dyn Error + 'static)) {
    let causes = flatten_error_causes(error);
    let outcome = if panicked { "panicked" } else { "failed" };
    if causes.is_empty() {
        tracing::error!(
            event = "task.failed",
            task_name = %task,
            finding = true,
            "task '{task}' {outcome}"
        );
    } else {
        tracing::error!(
            event = "task.failed",
            task_name = %task,
            finding = true,
            "task '{task}' {outcome}: {causes}"
        );
    }
}

fn diagnostic_from_error(err: &(dyn Error + 'static)) -> Diagnostic {
    let mut headline: Option<String> = None;
    let mut location: Option<PathBuf> = None;
    let mut notes = Vec::new();
    let mut log_path: Option<PathBuf> = None;
    let mut help: Option<String> = None;

    let mut current = Some(err);
    while let Some(node) = current {
        if let Some((diagnostic, source)) = diagnostic_node(node) {
            match headline.as_mut() {
                Some(_) => notes.push(diagnostic.headline.clone()),
                None => headline = Some(diagnostic.headline.clone()),
            }
            if location.is_none() {
                location.clone_from(&diagnostic.location);
            }
            if log_path.is_none() {
                log_path.clone_from(&diagnostic.log_path);
            }
            if help.is_none() {
                help.clone_from(&diagnostic.help);
            }
            notes.extend(diagnostic.notes.iter().cloned());
            current = source;
        } else {
            let message = node_own_message(node);
            if !message.is_empty() && !is_variant_label(&message) {
                match headline.as_mut() {
                    Some(_) => notes.push(message),
                    None => headline = Some(message),
                }
            }
            current = node.source();
        }
    }

    Diagnostic {
        headline: headline.unwrap_or_else(|| "command failed".to_string()),
        location,
        notes,
        log_path,
        help,
    }
}

fn error_chain_messages(err: &(dyn Error + 'static)) -> Vec<String> {
    let mut messages = Vec::new();
    let mut current = Some(err);
    while let Some(node) = current {
        if let Some((diagnostic, source)) = diagnostic_node(node) {
            if !diagnostic.headline.is_empty() {
                messages.push(diagnostic.headline.clone());
            }
            current = source;
        } else {
            let message = node_own_message(node);
            if !message.is_empty() && !is_variant_label(&message) {
                messages.push(message);
            }
            current = node.source();
        }
    }
    messages
}

fn diagnostic_node<'a>(
    node: &'a (dyn Error + 'static),
) -> Option<(&'a Diagnostic, Option<&'a (dyn Error + 'static)>)> {
    if let Some(error) = node.downcast_ref::<WrightError>()
        && let WrightError::Diagnostic(diagnostic) = error
    {
        return Some((
            &diagnostic.diagnostic,
            diagnostic
                .source
                .as_ref()
                .map(|source| source.as_ref() as &(dyn Error + 'static)),
        ));
    }
    node.downcast_ref::<DiagnosticError>().map(|error| {
        (
            &error.diagnostic,
            error
                .source
                .as_ref()
                .map(|source| source.as_ref() as &(dyn Error + 'static)),
        )
    })
}

fn node_own_message(err: &(dyn Error + 'static)) -> String {
    let full = err.to_string();
    let own = match err.source() {
        Some(source) => {
            let child = source.to_string();
            if full == child {
                String::new()
            } else if !child.is_empty() && full.ends_with(&child) {
                full[..full.len() - child.len()]
                    .trim_end_matches([' ', ':'])
                    .to_string()
            } else {
                full
            }
        }
        None => full,
    };
    strip_variant_labels(&own)
}

fn strip_variant_labels(message: &str) -> String {
    let mut value = message;
    for _ in 0..4 {
        match value.split_once(": ") {
            Some((head, rest)) if is_variant_label(head) && !rest.is_empty() => value = rest,
            _ => break,
        }
    }
    value.to_string()
}

fn is_variant_label(segment: &str) -> bool {
    matches!(
        segment,
        "parse error"
            | "I/O error"
            | "database error"
            | "forge error"
            | "deploy error"
            | "remove error"
            | "part error"
            | "config error"
            | "access denied"
            | "lock error"
            | "version error"
            | "dependency error"
            | "part not found"
            | "part already deployed"
            | "upgrade error"
            | "script error"
            | "validation error"
            | "isolation error"
            | "network error"
            | "TOML deserialization error"
            | "SQLite error"
            | "cache error"
    )
}

fn tail_lines(path: &Path, max: usize) -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};

    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let Ok(metadata) = file.metadata() else {
        return Vec::new();
    };
    let start = metadata.len().saturating_sub(64 * 1024);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut buffer = Vec::new();
    if file.read_to_end(&mut buffer).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&buffer);

    let mut lines: Vec<&str> = text.lines().collect();
    if start > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    let begin = lines.len().saturating_sub(max);
    lines[begin..]
        .iter()
        .map(|line| term::sanitize_terminal_text(&line.trim_end().replace('\t', "    ")))
        .filter(|line| !line.is_empty())
        .collect()
}

/// Rows that must never be truncated: the user's next action (`help`), the
/// artifact under inspection (`location`, `log`), and the exact values being
/// compared (`expected`, `actual`). Everything else is width-safe.
fn is_untruncated_row(plain: &str) -> bool {
    ["location ", "expected ", "actual ", "log ", "help "]
        .iter()
        .any(|label| plain.starts_with(label))
        || plain.contains("(see log:")
}

fn fit_report(lines: Vec<String>, options: RenderOptions) -> Vec<String> {
    let Some(width) = options.width else {
        return lines;
    };
    lines
        .into_iter()
        .map(|line| {
            let plain = term::strip_ansi(&line);
            if is_untruncated_row(plain.trim_start()) {
                line
            } else {
                term::truncate_ansi(&line, width, "...")
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::{BatchFailures, TaskFailure, WrightError};
    use wright_model::diagnostic::Diagnostic;

    #[derive(Debug, thiserror::Error)]
    #[error("underlying failure")]
    struct Underlying;

    #[test]
    fn typed_diagnostic_keeps_location_notes_log_and_help_without_gutters() {
        let err = WrightError::diagnostic_with_source(
            Diagnostic::new("failed to verify integrity of `zlib.tar.gz`")
                .location("/var/cache/zlib.tar.gz")
                .note("expected: aaa")
                .note("  actual: bbb")
                .help("re-fetch the archive"),
            Underlying,
        );
        let lines = format_failure_report(&err, Path::new("/log"));
        let plain: Vec<String> = lines.iter().map(|l| term::strip_ansi(l)).collect();
        assert_eq!(
            plain[0],
            "error       failed to verify integrity of `zlib.tar.gz`"
        );
        assert_eq!(plain[1], "  location  /var/cache/zlib.tar.gz");
        assert_eq!(plain[2], "  expected  aaa");
        assert_eq!(plain[3], "  actual    bbb");
        assert!(
            plain.iter().any(|line| line.contains("underlying failure")),
            "{plain:?}"
        );
        assert!(
            plain
                .iter()
                .any(|line| line.contains("re-fetch the archive")),
            "{plain:?}"
        );
        for line in &plain {
            assert!(
                !line.contains("-->") && !line.starts_with("   |") && !line.starts_with("   =")
            );
        }
    }

    #[test]
    fn nested_diagnostic_preserves_context_headline() {
        let inner = WrightError::diagnostic(
            Diagnostic::new("failed to build package `zlib v1.3.1` in phase `compile`")
                .log("/tmp/compile.log")
                .help("run with --verbose"),
        );
        let outer = WrightError::context("task 'zlib' failed", inner);
        let diagnostic = diagnostic_from_error(&outer);
        assert_eq!(diagnostic.headline, "task 'zlib' failed");
        assert!(
            diagnostic
                .notes
                .iter()
                .any(|note| note.contains("failed to build package")),
            "{diagnostic:?}"
        );
        assert_eq!(
            diagnostic.log_path.as_deref(),
            Some(Path::new("/tmp/compile.log"))
        );
    }

    #[test]
    fn batch_report_uses_typed_task_notes() {
        let batch = BatchFailures {
            batch_num: 1,
            total_batches: 2,
            failures: vec![
                TaskFailure::failed(
                    "igc",
                    WrightError::diagnostic(Diagnostic::new("compile failed").note("exit code 1")),
                ),
                TaskFailure::panicked("neenee", WrightError::ForgeError("task panicked".into())),
            ],
        };
        let lines = format_batch_failure_report(&batch, Path::new("/log"));
        let plain: Vec<String> = lines.iter().map(|l| term::strip_ansi(l)).collect();
        assert!(plain[0].contains("2 tasks failed in batch 1/2"));
        assert!(plain.iter().any(|line| line == "  task 'igc' failed"));
        assert!(plain.iter().any(|line| line.contains("compile failed")));
        assert!(plain.iter().any(|line| line.contains("exit code 1")));
        assert!(plain.iter().any(|line| line == "  task 'neenee' panicked"));
    }

    #[test]
    fn batch_report_keeps_each_tasks_log_tail() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("compile.log");
        std::fs::write(&log, "step 1\nfatal error: boom\n").unwrap();

        let batch = BatchFailures {
            batch_num: 1,
            total_batches: 1,
            failures: vec![
                TaskFailure::failed(
                    "igc",
                    WrightError::diagnostic(
                        Diagnostic::new("failed to build package `igc` in phase `compile`")
                            .location("/src/igc")
                            .note("stage 'compile' failed with exit code 1")
                            .log(&log)
                            .help("fix the compiler error"),
                    ),
                ),
                TaskFailure::panicked("neenee", WrightError::ForgeError("task panicked".into())),
            ],
        };

        let lines = format_batch_failure_report(&batch, Path::new("/daily.log"));
        let plain: Vec<String> = lines.iter().map(|l| term::strip_ansi(l)).collect();
        assert!(
            plain.iter().any(|line| line.contains("fatal error: boom")),
            "per-task log tail missing: {plain:?}"
        );
        assert!(
            plain
                .iter()
                .any(|line| line.trim_start().starts_with("log ")),
            "per-task log pointer missing: {plain:?}"
        );
        assert!(
            plain.iter().any(|line| line.contains("/src/igc")),
            "per-task location missing: {plain:?}"
        );
        assert!(
            plain
                .iter()
                .any(|line| line.contains("fix the compiler error")),
            "per-task help missing: {plain:?}"
        );
    }

    #[test]
    fn drilldown_preserves_integrity_fields_and_help() {
        let err = WrightError::diagnostic(
            Diagnostic::new("failed to verify integrity of `openssl-3.3.2.tar.gz`")
                .location("/var/cache/pkg/sources/openssl-3.3.2.tar.gz")
                .note("expected: e3b0")
                .note("actual: 8f43")
                .help("run `wright clean --sources` to re-fetch"),
        );
        let drilldown = extract_stage_failure_drilldown(&err);
        let details: Vec<String> = format_drilldown_details(&drilldown)
            .into_iter()
            .map(|l| term::strip_ansi(&l))
            .collect();
        assert!(
            details
                .iter()
                .any(|l| l == "  location  /var/cache/pkg/sources/openssl-3.3.2.tar.gz"),
            "location missing: {details:?}"
        );
        assert!(
            details.iter().any(|l| l == "  expected  e3b0"),
            "expected missing: {details:?}"
        );
        assert!(
            details.iter().any(|l| l == "  actual    8f43"),
            "actual missing: {details:?}"
        );
        assert!(
            details
                .iter()
                .any(|l| l.starts_with("  help      run `wright clean --sources`")),
            "help missing: {details:?}"
        );
    }

    #[test]
    fn labels_pad_before_styling_so_colour_never_merges_columns() {
        for name in ["location", "expected", "actual", "log", "help"] {
            for color in [false, true] {
                let plain = term::strip_ansi(&label(name, color));
                assert_eq!(
                    plain,
                    format!("{name:<LABEL_WIDTH$}"),
                    "label {name} color={color}"
                );
            }
        }
    }

    #[test]
    fn diagnostic_matrix_preserves_action_and_bounds_rows() {
        let err = WrightError::diagnostic(
            Diagnostic::new("failed to verify integrity of `zlib.tar.gz`")
                .location("/var/cache/pkg/sources/openssl-3.3.2.tar.gz")
                .note("expected: e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
                .note("actual: 8f434346648f6b96df89dda901c5176b10a6d83961dd3c1ac88b59b2dc327aa4")
                .help("run wright clean --sources to re-fetch the corrupted archive and retry the build"),
        );

        for width in [40, 60, 80, 120] {
            for color in [false, true] {
                let lines = format_failure_report_with(
                    &err,
                    Path::new("/log"),
                    RenderOptions::fixed(Some(width), color),
                );
                let plain: Vec<String> = lines.iter().map(|line| term::strip_ansi(line)).collect();

                for line in &plain {
                    assert!(
                        term::visible_width(line) <= width,
                        "width={width} color={color} row overflows: {line:?}"
                    );
                }
                assert!(
                    plain.iter().any(|line| line.starts_with("  help      ")),
                    "width={width} color={color} help row missing: {plain:?}"
                );
                let joined = plain
                    .iter()
                    .map(|line| line.trim())
                    .collect::<Vec<_>>()
                    .join(" ");
                assert!(
                    joined.contains(
                        "run wright clean --sources to re-fetch the corrupted archive and retry the build"
                    ),
                    "width={width} color={color} help text lost: {plain:?}"
                );

                let has_ansi = lines.iter().any(|line| line.contains('\x1b'));
                assert_eq!(has_ansi, color, "colour policy ignored at width={width}");
            }
        }
    }

    #[test]
    fn unbounded_render_keeps_each_field_on_one_line_for_the_log() {
        let err = WrightError::diagnostic(
            Diagnostic::new("failed").help("run wright clean --sources to re-fetch"),
        );
        let lines = format_failure_report_with(
            &err,
            Path::new("/log"),
            RenderOptions {
                width: None,
                color: false,
            },
        );
        assert!(
            lines
                .iter()
                .any(|line| line == "  help      run wright clean --sources to re-fetch"),
            "log copy must not be pre-wrapped: {lines:?}"
        );
        assert!(
            lines.iter().all(|line| !line.contains('\x1b')),
            "log copy must be uncoloured: {lines:?}"
        );
    }

    #[test]
    fn actionable_rows_are_never_truncated() {
        for row in [
            "help      use 'x:*' for the whole plan",
            "location  /var/cache/zlib.tar.gz",
            "expected  aaa",
            "actual    bbb",
            "log       /tmp/compile.log",
        ] {
            assert!(is_untruncated_row(row), "row should survive: {row}");
        }
        assert!(!is_untruncated_row("error: a long headline"));
    }

    #[test]
    fn bootstrap_diagnostic_has_no_trace_hint() {
        let lines = format_diagnostic(
            &Diagnostic::new("failed to load config").help("fix the file"),
            None,
        );
        let plain: Vec<String> = lines.iter().map(|l| term::strip_ansi(l)).collect();
        assert!(plain.iter().any(|line| line.contains("fix the file")));
        assert!(!plain.iter().any(|line| line.contains("for the full trace")));
    }

    #[test]
    fn panic_report_contains_payload_and_location() {
        let payload = "boom";
        let lines = format_panic_report(&payload, None);
        assert!(lines[0].contains("internal error: boom"));
        assert!(lines.iter().any(|line| line.contains("rerun with `-v`")));
    }
}
