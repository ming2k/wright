//! Terminal geometry, width-safe text, and path compaction.
//!
//! The Cargo-style output contract is width-sensitive: a status line that
//! wraps at the terminal edge loses the 12-column alignment channel for every
//! following line. Helpers in this module are the single place that measures
//! terminal cells and shortens paths before text reaches a status row.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Width used when the terminal does not report a column count.
pub const FALLBACK_WIDTH: usize = 80;

/// True when stderr is attached to a terminal. Dynamic progress and
/// terminal-width truncation are gated on this.
pub fn is_stderr_tty() -> bool {
    std::io::stderr().is_terminal()
}

/// Current terminal width in cells.
///
/// The `TIOCGWINSZ` ioctl on stderr is authoritative because it reflects a
/// terminal resize immediately. `COLUMNS` is the fallback for non-TTY runners
/// and test harnesses that pin a width; [`FALLBACK_WIDTH`] is last.
pub fn terminal_width() -> usize {
    #[cfg(unix)]
    {
        // SAFETY: `winsize` is a plain C struct; zeroing it is valid, and the
        // ioctl writes only into the provided storage.
        let mut size: libc::winsize = unsafe { std::mem::zeroed() };
        // SAFETY: stderr is a valid fd for TIOCGWINSZ; a non-terminal simply
        // returns an error, which is ignored.
        let rc = unsafe { libc::ioctl(libc::STDERR_FILENO, libc::TIOCGWINSZ, &mut size) };
        if rc == 0 && size.ws_col > 0 {
            return size.ws_col as usize;
        }
    }

    if let Some(cols) = std::env::var_os("COLUMNS")
        .and_then(|value| value.to_str().and_then(|s| s.parse::<usize>().ok()))
        .filter(|cols| *cols > 0)
    {
        return cols;
    }

    FALLBACK_WIDTH
}

/// Usable line width: one cell short of the terminal edge so the terminal's
/// pending auto-wrap never triggers when a full-width line is written.
pub fn safe_terminal_width() -> usize {
    terminal_width().saturating_sub(1).max(1)
}

/// Current terminal height in rows (`TIOCGWINSZ`, `LINES`, or 24 fallback).
pub fn terminal_height() -> usize {
    #[cfg(unix)]
    {
        let mut size: libc::winsize = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::ioctl(libc::STDERR_FILENO, libc::TIOCGWINSZ, &mut size) };
        if rc == 0 && size.ws_row > 0 {
            return size.ws_row as usize;
        }
    }

    if let Some(rows) = std::env::var_os("LINES")
        .and_then(|value| value.to_str().and_then(|s| s.parse::<usize>().ok()))
        .filter(|rows| *rows > 0)
    {
        return rows;
    }

    24
}

/// Erase `count` lines immediately above the cursor on a TTY (`\r\x1b[{count}A\x1b[J`).
pub fn erase_previous_lines_if_tty(count: usize) {
    if count == 0 || !is_stderr_tty() {
        return;
    }
    use std::io::Write;
    let mut stderr = std::io::stderr().lock();
    let seq = format!("\r\x1b[{count}A\x1b[J");
    let _ = stderr.write_all(seq.as_bytes());
    let _ = stderr.flush();
}

/// Remove ANSI escapes and C0 control characters other than newline and tab.
/// Use this for any text that originated outside the CLI (error payloads,
/// subprocess output, plan metadata) before printing it to a terminal.
pub fn sanitize_terminal_text(text: &str) -> String {
    strip_ansi(text)
        .chars()
        .filter(|ch| matches!(ch, '\n' | '\t') || !ch.is_control())
        .collect()
}

/// Like [`sanitize_terminal_text`], but also folds newlines and tabs into
/// spaces for fields that must occupy exactly one line.
pub fn sanitize_single_line(text: &str) -> String {
    sanitize_terminal_text(text)
        .chars()
        .map(|ch| if matches!(ch, '\n' | '\t') { ' ' } else { ch })
        .collect()
}

/// Width of `text` in terminal cells, ignoring ANSI CSI escape sequences.
pub fn visible_width(text: &str) -> usize {
    UnicodeWidthStr::width(strip_ansi(text).as_str())
}

/// Remove ANSI CSI escape sequences (`ESC [ ... final-byte`) from `text`.
pub fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\x1b' {
            out.push(ch);
            continue;
        }
        if chars.peek() != Some(&'[') {
            continue;
        }
        chars.next();
        for next in chars.by_ref() {
            if ('@'..='~').contains(&next) {
                break;
            }
        }
    }
    out
}

/// Truncate plain (uncoloured) text to at most `max` terminal cells.
///
/// When truncation happens, `suffix` is appended and its width is included in
/// the budget. The suffix is never split; if `max` is smaller than the suffix,
/// the suffix is returned as-is. Callers must not pass ANSI-coloured text.
pub fn truncate_visible(text: &str, max: usize, suffix: &str) -> String {
    if visible_width(text) <= max {
        return text.to_string();
    }

    let suffix_width = visible_width(suffix);
    if max <= suffix_width {
        return take_width(suffix, max);
    }

    let budget = max - suffix_width;
    let mut out = take_width(text, budget);
    out.push_str(suffix);
    out
}

pub(crate) fn take_width(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut width = 0;
    for ch in text.chars() {
        let ch_width = UnicodeWidthChar::width(ch).unwrap_or(0);
        if width + ch_width > max {
            break;
        }
        out.push(ch);
        width += ch_width;
    }
    out
}

/// Truncate text that may contain ANSI CSI sequences, preserving escape
/// sequences and appending a reset when colour was active.
pub fn truncate_ansi(text: &str, max: usize, suffix: &str) -> String {
    if visible_width(text) <= max {
        return text.to_string();
    }

    let suffix_width = visible_width(suffix);
    if max <= suffix_width {
        return take_width(suffix, max);
    }

    let budget = max - suffix_width;
    let mut out = String::new();
    let mut width = 0;
    let mut chars = text.chars().peekable();
    let mut had_ansi = false;

    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            had_ansi = true;
            out.push(ch);
            if chars.peek() == Some(&'[') {
                out.push(chars.next().unwrap());
                for next in chars.by_ref() {
                    out.push(next);
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            continue;
        }

        let ch_width = UnicodeWidthChar::width(ch).unwrap_or(0);
        if width + ch_width > budget {
            break;
        }
        out.push(ch);
        width += ch_width;
    }

    out.push_str(suffix);
    if had_ansi {
        out.push_str("\x1b[0m");
    }
    out
}

/// Shorten an absolute local path for a status row.
///
/// Preference order: `~/…` under `$HOME`, a cwd-relative path, then the
/// existing middle-compaction helper for paths that are still long.
pub fn shorten_path(path: &str) -> String {
    let cwd = std::env::current_dir().ok();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    shorten_path_with(path, cwd.as_deref(), home.as_deref())
}

fn shorten_path_with(path: &str, cwd: Option<&Path>, home: Option<&Path>) -> String {
    let candidate = Path::new(path);

    if let Some(home) = home
        && let Ok(rest) = candidate.strip_prefix(home)
    {
        if rest.as_os_str().is_empty() {
            return "~".to_string();
        }
        return format!("~/{}", rest.display());
    }

    if let Some(cwd) = cwd
        && let Ok(rest) = candidate.strip_prefix(cwd)
        && !rest.as_os_str().is_empty()
    {
        return rest.display().to_string();
    }

    if path.len() > 60 && candidate.is_absolute() {
        crate::util::compact_path(path)
    } else {
        path.to_string()
    }
}

/// Replace absolute local paths embedded in a message with their compact
/// form. URLs (`https://…`, `file://…`) are deliberately left untouched.
pub fn compact_paths_in_text(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;

    while index < chars.len() {
        if chars[index] == '/' && is_path_start(&chars, index) {
            let start = index;
            let mut end = index;
            while end < chars.len() && !is_path_end(chars[end]) {
                end += 1;
            }

            let mut trailing = String::new();
            while end > start && matches!(chars[end - 1], ':' | ',' | ';') {
                trailing.insert(0, chars[end - 1]);
                end -= 1;
            }

            if end > start {
                let raw: String = chars[start..end].iter().collect();
                out.push_str(&shorten_path(&raw));
                out.push_str(&trailing);
            } else {
                out.push('/');
            }
            index = end + trailing.chars().count();
            continue;
        }

        out.push(chars[index]);
        index += 1;
    }

    out
}

fn is_path_start(chars: &[char], index: usize) -> bool {
    if index + 1 >= chars.len() || chars[index + 1] == '/' {
        return false;
    }
    if index == 0 {
        return true;
    }
    matches!(
        chars[index - 1],
        ' ' | '\t' | '\n' | '(' | '[' | '{' | '\'' | '"' | '`' | '=' | ':'
    )
}

fn is_path_end(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, ')' | ']' | '}' | ',' | ';' | '\'' | '"' | '`')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_width_ignores_ansi() {
        let text = "\x1b[1;36mFetching\x1b[0m linux.tar.xz";
        assert_eq!(visible_width(text), "Fetching linux.tar.xz".len());
    }

    #[test]
    fn truncate_keeps_budget_and_appends_suffix() {
        assert_eq!(truncate_visible("abcdef", 10, "..."), "abcdef");
        assert_eq!(truncate_visible("abcdef", 5, "..."), "ab...");
        assert_eq!(visible_width(&truncate_visible("abcdef", 5, "...")), 5);
        assert_eq!(truncate_visible("abcdef", 2, "..."), "..");
    }

    #[test]
    fn sanitize_strips_ansi_and_control_bytes_but_keeps_newlines_and_tabs() {
        let text = "a\x1b[31mb\x07c\rd\ne\tf";
        assert_eq!(sanitize_terminal_text(text), "abcd\ne\tf");
        assert_eq!(sanitize_single_line(text), "abcd e f");
    }

    #[test]
    fn ansi_truncation_preserves_escapes_and_resets() {
        let text = "\x1b[1;36mabcdef\x1b[0m";
        let truncated = truncate_ansi(text, 5, "...");
        assert!(truncated.starts_with("\x1b[1;36m"));
        assert!(truncated.ends_with("\x1b[0m"));
        assert_eq!(visible_width(&truncated), 5);
    }

    #[test]
    fn shorten_prefers_home_then_cwd() {
        let home = Path::new("/home/alice");
        let cwd = Path::new("/work/wright");
        assert_eq!(
            shorten_path_with("/home/alice/plans/zlib", Some(cwd), Some(home)),
            "~/plans/zlib"
        );
        assert_eq!(
            shorten_path_with("/work/wright/plans/zlib", Some(cwd), Some(home)),
            "plans/zlib"
        );
        assert_eq!(
            shorten_path_with("/var/cache/pkg/zlib", Some(cwd), Some(home)),
            "/var/cache/pkg/zlib"
        );
        let long_relative = "a/very/long/relative/path/that/keeps/going/and/going/to/a/file.txt";
        assert_eq!(
            shorten_path_with(long_relative, Some(cwd), Some(home)),
            long_relative
        );
    }

    #[test]
    fn path_compaction_skips_urls_and_keeps_punctuation() {
        let text = "see https://example.com/a/b and /home/alice/x.log)";
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let expected = if home.as_deref() == Some(Path::new("/home/alice")) {
            "see https://example.com/a/b and ~/x.log)"
        } else {
            "see https://example.com/a/b and /home/alice/x.log)"
        };
        assert_eq!(compact_paths_in_text(text), expected);
    }
}
