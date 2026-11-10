//! Dependency-free diagnostic value shared by the engine and the isolation
//! boundary.
//!
//! This type carries *data only*. Rendering (ANSI, log-tail reading, progress
//! coordination) belongs to the application layer; keeping the value here
//! lets lower crates return structured failures without depending on the CLI.

use std::fmt;
use std::path::PathBuf;

/// A structured fatal-error report.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Diagnostic {
    /// One-line `error:` headline.
    pub headline: String,
    /// Optional source location shown after `-->`.
    pub location: Option<PathBuf>,
    /// Additional `=` rows. Embedded newlines become separate rows; terminal
    /// control sequences are sanitized by the application renderer.
    pub notes: Vec<String>,
    /// Optional log file whose tail is embedded in the report.
    pub log_path: Option<PathBuf>,
    /// Optional `help:` text.
    pub help: Option<String>,
}

impl Diagnostic {
    pub fn new(headline: impl Into<String>) -> Self {
        Self {
            headline: headline.into(),
            ..Self::default()
        }
    }

    pub fn location(mut self, path: impl Into<PathBuf>) -> Self {
        self.location = Some(path.into());
        self
    }

    pub fn note(mut self, note: impl Into<String>) -> Self {
        self.notes.push(note.into());
        self
    }

    pub fn notes<I, S>(mut self, notes: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.notes.extend(notes.into_iter().map(Into::into));
        self
    }

    pub fn log(mut self, path: impl Into<PathBuf>) -> Self {
        self.log_path = Some(path.into());
        self
    }

    pub fn help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.headline)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builders_keep_typed_fields() {
        let diagnostic = Diagnostic::new("failed")
            .location("/tmp/source")
            .note("expected: a")
            .notes(["actual: b"])
            .log("/tmp/build.log")
            .help("retry");
        assert_eq!(diagnostic.headline, "failed");
        assert_eq!(
            diagnostic.location.as_deref(),
            Some(std::path::Path::new("/tmp/source"))
        );
        assert_eq!(diagnostic.notes, vec!["expected: a", "actual: b"]);
        assert_eq!(
            diagnostic.log_path.as_deref(),
            Some(std::path::Path::new("/tmp/build.log"))
        );
        assert_eq!(diagnostic.help.as_deref(), Some("retry"));
    }
}
