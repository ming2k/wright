//! Typed diagnostic rendering and the single fatal-error boundary.
//!
//! Commands return `Result`; the binary entry point calls
//! [`report_fatal_error`]. Rendering consumes [`Diagnostic`] fields directly
//! and never parses conventions such as `path:` or `(see log:)` out of
//! Display text.

use std::error::Error;
use std::path::{Path, PathBuf};

use wright_model::diagnostic::Diagnostic;

use crate::error::{BatchFailures, DiagnosticError, WrightError};
use crate::util::logging::{ANSI_BOLD_BLUE, format_error_raw, style, suppress_cli_output};
use crate::util::progress;
use crate::util::term;

/// Render a fatal error chain. A [`DiagnosticError`] anywhere in the chain
/// contributes its typed location, notes, log, and help; the chain's first
/// message remains the headline.
pub fn format_failure_report(err: &(dyn Error + 'static), log_path: &Path) -> Vec<String> {
    truncate_report(format_failure_report_body(err, log_path))
}

fn format_failure_report_body(err: &(dyn Error + 'static), log_path: &Path) -> Vec<String> {
    let diagnostic = diagnostic_from_error(err);
    format_diagnostic_body(&diagnostic, Some(log_path))
}

/// Render the settlement report for a batch with more than one failed task.
///
/// Each task keeps its own typed block, including location, notes, log tail,
/// and help. Nesting the blocks is deliberate: a batch can contain several
/// independent build failures, and flattening them into one diagnostic would
/// either lose the per-task log pointers or attach the wrong log to the wrong
/// task.
pub fn format_batch_failure_report(failures: &BatchFailures, log_path: &Path) -> Vec<String> {
    truncate_report(format_batch_failure_report_body(failures, log_path))
}

fn format_batch_failure_report_body(failures: &BatchFailures, log_path: &Path) -> Vec<String> {
    let mut lines = vec![format_error_raw(&failures.to_string())];
    lines.push(style("   |", ANSI_BOLD_BLUE));

    for failure in &failures.failures {
        lines.push(format!(
            "{}{}",
            style("   = ", ANSI_BOLD_BLUE),
            term::sanitize_single_line(&failure.headline())
        ));
        let task = diagnostic_from_error(&failure.error);
        for line in format_diagnostic_body(&task, None) {
            // Align nested block text with the task identity after `= `.
            lines.push(format!("      {line}"));
        }
    }

    lines.push(style("   |", ANSI_BOLD_BLUE));
    lines.push(format!(
        "{}see {} for the full trace.",
        style("help: ", ANSI_BOLD_BLUE),
        term::sanitize_single_line(&crate::util::compact_path(&log_path.display().to_string()))
    ));
    lines
}

/// Render a diagnostic block. `daily_log` is the fallback "full trace" path;
/// pass `None` before logging is initialized.
pub fn format_diagnostic(diagnostic: &Diagnostic, daily_log: Option<&Path>) -> Vec<String> {
    truncate_report(format_diagnostic_body(diagnostic, daily_log))
}

fn format_diagnostic_body(diagnostic: &Diagnostic, daily_log: Option<&Path>) -> Vec<String> {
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

    let mut lines = vec![format_error_raw(headline)];

    if let Some(location) = &diagnostic.location {
        lines.push(format!(
            "{} {}",
            style("  -->", ANSI_BOLD_BLUE),
            term::sanitize_single_line(&location.display().to_string())
        ));
    }

    if !notes.is_empty() || !tail.is_empty() {
        lines.push(style("   |", ANSI_BOLD_BLUE));
        for note in &notes {
            for line in note.lines() {
                lines.push(format!("{}{}", style("   = ", ANSI_BOLD_BLUE), line));
            }
        }
        if !tail.is_empty() {
            for line in &tail {
                lines.push(format!("{} {}", style("  |", ANSI_BOLD_BLUE), line));
            }
            lines.push(style("   |", ANSI_BOLD_BLUE));
            let note = format!(
                "showing last {} line{} of build output",
                tail.len(),
                if tail.len() == 1 { "" } else { "s" }
            );
            lines.push(format!("{}{}", style("   = note: ", ANSI_BOLD_BLUE), note));
        } else if !notes.is_empty() {
            lines.push(style("   |", ANSI_BOLD_BLUE));
        }
    }

    if let Some(log_path) = &diagnostic.log_path {
        lines.push(format!(
            "{}{}",
            style("   = log:  ", ANSI_BOLD_BLUE),
            term::sanitize_single_line(&log_path.display().to_string())
        ));
    }

    if let Some(help) = &diagnostic.help {
        let label = if diagnostic.log_path.is_some() {
            "   = help: "
        } else {
            "help: "
        };
        lines.push(format!(
            "{}{}",
            style(label, ANSI_BOLD_BLUE),
            term::sanitize_single_line(help)
        ));
    } else if let Some(daily_log) = daily_log {
        lines.push(format!(
            "{}see {} for the full trace.",
            style("help: ", ANSI_BOLD_BLUE),
            term::sanitize_single_line(&crate::util::compact_path(
                &daily_log.display().to_string()
            ))
        ));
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
    progress::clear();
    progress::stop();
    suppress_cli_output();

    let body = match err {
        WrightError::BatchFailures(failures) => {
            format_batch_failure_report_body(failures, log_path)
        }
        _ => format_failure_report_body(err, log_path),
    };

    // Preserve the full, untruncated typed report in the structured log,
    // including fields intentionally omitted from the compact immediate
    // notice. The CLI layer is already suppressed, so this is file-log only.
    let plain = body
        .iter()
        .map(|line| term::strip_ansi(line))
        .collect::<Vec<_>>()
        .join("\n");
    tracing::error!(
        event = "command.diagnostic",
        diagnostic = %plain,
        "fatal diagnostic"
    );

    for line in truncate_report(body) {
        progress::term_println(&line);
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
            | "ambiguous target"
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

fn truncate_report(lines: Vec<String>) -> Vec<String> {
    if !term::is_stderr_tty() {
        return lines;
    }
    let width = term::safe_terminal_width();
    lines
        .into_iter()
        .map(|line| {
            // Keep actionable paths intact even on a narrow terminal; the
            // block layout has no 12-column channel to corrupt. Inspect the
            // ANSI-stripped text so a coloured prefix does not defeat the
            // check.
            let plain = term::strip_ansi(&line);
            let plain = plain.trim_start();
            if plain.starts_with("= log:")
                || plain.starts_with("= help:")
                || plain.starts_with("help:")
                || plain.starts_with("-->")
                || plain.contains("(see log:")
            {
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
    fn typed_diagnostic_keeps_location_notes_log_and_help() {
        let err = WrightError::diagnostic_with_source(
            Diagnostic::new("failed to verify integrity of `zlib.tar.gz`")
                .location("/var/cache/zlib.tar.gz")
                .note("expected: aaa")
                .note("  actual: bbb")
                .help("re-fetch the archive"),
            Underlying,
        );
        let lines = format_failure_report(&err, Path::new("/log"));
        assert_eq!(
            lines[0],
            "error: failed to verify integrity of `zlib.tar.gz`"
        );
        assert_eq!(lines[1], "  --> /var/cache/zlib.tar.gz");
        assert_eq!(lines[2], "   |");
        assert_eq!(lines[3], "   = expected: aaa");
        assert_eq!(lines[4], "   =   actual: bbb");
        assert!(
            lines.iter().any(|line| line.contains("underlying failure")),
            "{lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line.contains("re-fetch the archive")),
            "{lines:?}"
        );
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
        assert!(lines[0].contains("2 tasks failed in batch 1/2"));
        assert!(
            lines
                .iter()
                .any(|line| line.contains("= task 'igc' failed"))
        );
        assert!(lines.iter().any(|line| line.contains("compile failed")));
        assert!(lines.iter().any(|line| line.contains("exit code 1")));
        assert!(
            lines
                .iter()
                .any(|line| line.contains("= task 'neenee' panicked"))
        );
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
        assert!(
            lines.iter().any(|line| line.contains("fatal error: boom")),
            "per-task log tail missing: {lines:?}"
        );
        assert!(
            lines.iter().any(|line| line.contains("= log:")),
            "per-task log pointer missing: {lines:?}"
        );
        assert!(
            lines.iter().any(|line| line.contains("/src/igc")),
            "per-task location missing: {lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line.contains("fix the compiler error")),
            "per-task help missing: {lines:?}"
        );
    }

    #[test]
    fn bootstrap_diagnostic_has_no_trace_hint() {
        let lines = format_diagnostic(
            &Diagnostic::new("failed to load config").help("fix the file"),
            None,
        );
        assert!(lines.iter().any(|line| line.contains("help: fix the file")));
        assert!(!lines.iter().any(|line| line.contains("for the full trace")));
    }

    #[test]
    fn panic_report_contains_payload_and_location() {
        let payload = "boom";
        let lines = format_panic_report(&payload, None);
        assert!(lines[0].contains("internal error: boom"));
        assert!(lines.iter().any(|line| line.contains("rerun with `-v`")));
    }
}
