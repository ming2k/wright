pub use wright_model::diagnostic::Diagnostic;

/// A structured diagnostic plus its underlying source (if any).
///
/// The renderer consumes [`Diagnostic`] fields directly. It never parses
/// `path:` / `expected:` / `(see log:)` conventions out of Display text.
#[derive(Debug, thiserror::Error)]
#[error("{diagnostic}")]
pub struct DiagnosticError {
    pub diagnostic: Diagnostic,
    #[source]
    pub source: Option<Box<dyn std::error::Error + Send + Sync>>,
}

impl DiagnosticError {
    pub fn new(diagnostic: Diagnostic) -> Self {
        Self {
            diagnostic,
            source: None,
        }
    }

    pub fn with_source(
        diagnostic: Diagnostic,
        source: impl Into<Box<dyn std::error::Error + Send + Sync>>,
    ) -> Self {
        Self {
            diagnostic,
            source: Some(source.into()),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum WrightError {
    #[error("parse error: {0}")]
    ParseError(String),

    #[error("I/O error: {0}")]
    IoError(#[from] std::io::Error),

    #[error("database error: {0}")]
    DatabaseError(String),

    #[error("cancelled by user")]
    Cancelled,

    #[error("forge error: {0}")]
    ForgeError(String),

    #[error("deploy error: {0}")]
    DeployError(String),

    #[error("remove error: {0}")]
    RemoveError(String),

    #[error("part error: {0}")]
    PartError(String),

    #[error("config error: {0}")]
    ConfigError(String),

    #[error("lock error: {0}")]
    LockError(String),

    #[error("version error: {0}")]
    VersionError(String),

    #[error("dependency error: {0}")]
    DependencyError(String),

    #[error("part not found: {0}")]
    PartNotFound(String),

    #[error("ambiguous target: {0}")]
    AmbiguousTarget(String),

    #[error("part already deployed: {0}")]
    PartAlreadyInstalled(String),

    #[error("upgrade error: {0}")]
    UpgradeError(String),

    #[error("script error: {0}")]
    ScriptError(String),

    #[error("validation error: {0}")]
    ValidationError(String),

    #[error("isolation error: {0}")]
    IsolationError(String),

    #[error("network error: {0}")]
    NetworkError(String),

    #[error("TOML deserialization error: {0}")]
    TomlError(#[from] toml::de::Error),

    /// Structured context wrapper: keeps the underlying error as a real
    /// `source()` so failure reports walk the actual chain instead of
    /// re-parsing flattened text. Display still nests (`"{msg}: {source}"`),
    /// so single-line logs keep the full chain. Construct via
    /// [`WrightError::context`].
    #[error("{msg}: {source}")]
    Context {
        msg: String,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },

    #[error("{0}")]
    Diagnostic(#[source] Box<DiagnosticError>),

    #[error(transparent)]
    BatchFailures(#[from] BatchFailures),

    #[error(transparent)]
    Model(#[from] wright_model::ModelError),

    #[error(transparent)]
    Plan(#[from] wright_plan::PlanError),

    #[error(transparent)]
    Part(#[from] wright_part::PartError),

    #[error(transparent)]
    Config(#[from] wright_config::ConfigError),

    #[error(transparent)]
    Resolve(#[from] wright_resolve::ResolveError),

    #[error(transparent)]
    State(#[from] wright_registry::StateError),
}

impl WrightError {
    /// Wrap `source` with a context message, preserving the error chain
    /// (unlike `Variant(format!("…: {}", e))`, which flattens it).
    pub fn context(
        msg: impl Into<String>,
        source: impl Into<Box<dyn std::error::Error + Send + Sync>>,
    ) -> Self {
        Self::Context {
            msg: msg.into(),
            source: source.into(),
        }
    }

    /// Build a structured diagnostic without an underlying source.
    pub fn diagnostic(diagnostic: Diagnostic) -> Self {
        Self::Diagnostic(Box::new(DiagnosticError::new(diagnostic)))
    }

    /// Build a structured diagnostic with an underlying source chain.
    pub fn diagnostic_with_source(
        diagnostic: Diagnostic,
        source: impl Into<Box<dyn std::error::Error + Send + Sync>>,
    ) -> Self {
        Self::Diagnostic(Box::new(DiagnosticError::with_source(diagnostic, source)))
    }
}

impl From<crate::isolation::IsolationError> for WrightError {
    fn from(error: crate::isolation::IsolationError) -> Self {
        match error {
            crate::isolation::IsolationError::Cancelled => Self::Cancelled,
            crate::isolation::IsolationError::Diagnostic(diagnostic) => {
                Self::diagnostic(*diagnostic)
            }
            crate::isolation::IsolationError::Io { operation, source } => {
                Self::context(operation, source)
            }
            error => Self::IsolationError(error.to_string()),
        }
    }
}

impl From<wright_scheduler::SchedulerError> for WrightError {
    fn from(error: wright_scheduler::SchedulerError) -> Self {
        match error {
            wright_scheduler::SchedulerError::Cancelled => Self::Cancelled,
            wright_scheduler::SchedulerError::Io { path, source } => {
                Self::context(format!("I/O error at {}", path.display()), source)
            }
            error => Self::ForgeError(error.to_string()),
        }
    }
}

/// A single task that failed (or panicked) while its batch ran in parallel.
///
/// Tasks within one batch have no inter-dependencies, so a failure never
/// interrupts its siblings — every failure is collected and the batch is
/// settled as a whole once no task is left running (see [`BatchFailures`]).
#[derive(Debug)]
pub struct TaskFailure {
    /// Task name as scheduled in the execution plan (e.g. `linux-lts`,
    /// `gcc:bootstrap`).
    pub task: String,
    /// True when the task panicked rather than returning an error.
    pub panicked: bool,
    /// The error the task returned (or the panic payload, rendered).
    pub error: WrightError,
}

impl TaskFailure {
    pub fn failed(task: impl Into<String>, error: WrightError) -> Self {
        Self {
            task: task.into(),
            panicked: false,
            error,
        }
    }

    pub fn panicked(task: impl Into<String>, error: WrightError) -> Self {
        Self {
            task: task.into(),
            panicked: true,
            error,
        }
    }

    /// `task 'X' failed` / `task 'X' panicked` — headline without the
    /// cause chain.
    pub fn headline(&self) -> String {
        let outcome = if self.panicked { "panicked" } else { "failed" };
        format!("task '{}' {}", self.task, outcome)
    }

    /// Settle one failure. A typed diagnostic keeps its own headline
    /// (package/phase) and gains the task identity as a note; generic errors
    /// retain the `task 'x' failed` context wrapper.
    fn into_legacy_error(self) -> WrightError {
        let TaskFailure {
            task,
            panicked,
            error,
        } = self;
        if let WrightError::Diagnostic(diagnostic_error) = error {
            let DiagnosticError {
                mut diagnostic,
                source,
            } = *diagnostic_error;
            let outcome = if panicked { "panicked" } else { "failed" };
            diagnostic
                .notes
                .insert(0, format!("task '{task}' {outcome}"));
            match source {
                Some(source) => WrightError::diagnostic_with_source(diagnostic, source),
                None => WrightError::diagnostic(diagnostic),
            }
        } else {
            let outcome = if panicked { "panicked" } else { "failed" };
            WrightError::context(format!("task '{task}' {outcome}"), error)
        }
    }
}

/// Every failure of one fully settled batch.
///
/// A batch is the unit of dependency parallelism: its tasks have no
/// inter-dependencies, so all of them run to completion even when some
/// fail. Once the batch settles, the collected failures abort the workflow
/// together — the next batch never starts.
#[derive(Debug)]
pub struct BatchFailures {
    /// 1-based index of the batch within the execution plan.
    pub batch_num: usize,
    /// Total number of batches in the execution plan.
    pub total_batches: usize,
    /// Every task that failed, in completion order.
    pub failures: Vec<TaskFailure>,
}

impl BatchFailures {
    /// Settle a finished batch: no failures → `Ok(())`; exactly one → that
    /// failure promoted into the single-failure report, preserving its typed
    /// package/phase headline and log tail; more → the aggregated
    /// [`BatchFailures`] error.
    pub fn settle(
        batch_num: usize,
        total_batches: usize,
        mut failures: Vec<TaskFailure>,
    ) -> Result<()> {
        match failures.len() {
            0 => Ok(()),
            1 => Err(failures.pop().unwrap().into_legacy_error()),
            _ => Err(Self {
                batch_num,
                total_batches,
                failures,
            }
            .into()),
        }
    }
}

impl std::fmt::Display for BatchFailures {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let count = self.failures.len();
        let plural = if count == 1 { "" } else { "s" };
        if self.total_batches > 1 {
            write!(
                f,
                "{} task{} failed in batch {}/{}",
                count, plural, self.batch_num, self.total_batches
            )
        } else {
            write!(f, "{} task{} failed", count, plural)
        }
    }
}

impl std::error::Error for BatchFailures {}

pub type Result<T> = std::result::Result<T, WrightError>;

/// Extension trait that adds `.context()` to any Result, wrapping the
/// error in a structured [`WrightError::Context`] that preserves the
/// source chain.
pub trait WrightResultExt<T> {
    fn context(self, msg: impl std::fmt::Display) -> Result<T>;
}

impl<T, E: std::error::Error + Send + Sync + 'static> WrightResultExt<T>
    for std::result::Result<T, E>
{
    fn context(self, msg: impl std::fmt::Display) -> Result<T> {
        self.map_err(|e| WrightError::context(msg.to_string(), e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error as _;

    fn failure(task: &str) -> TaskFailure {
        TaskFailure::failed(task, WrightError::ForgeError("boom".into()))
    }

    #[test]
    fn settle_with_no_failures_is_ok() {
        assert!(BatchFailures::settle(1, 3, vec![]).is_ok());
    }

    #[test]
    fn settle_with_one_failure_keeps_legacy_report() {
        let err = BatchFailures::settle(1, 3, vec![failure("bison")]).unwrap_err();
        assert_eq!(err.to_string(), "task 'bison' failed: forge error: boom");
        // …while the chain stays structured for the terminal report.
        assert!(err.source().is_some());
    }

    #[test]
    fn settle_with_one_panic_keeps_legacy_report() {
        let err = BatchFailures::settle(
            1,
            1,
            vec![TaskFailure::panicked(
                "bison",
                WrightError::ForgeError("task panicked".into()),
            )],
        )
        .unwrap_err();
        assert_eq!(
            err.to_string(),
            "task 'bison' panicked: forge error: task panicked"
        );
    }

    #[test]
    fn diagnostic_preserves_source_chain() {
        #[derive(Debug, thiserror::Error)]
        #[error("root cause")]
        struct Root;

        let error =
            WrightError::diagnostic_with_source(Diagnostic::new("headline").note("detail"), Root);
        let diagnostic_source = error.source().expect("diagnostic error source");
        assert_eq!(diagnostic_source.to_string(), "headline");
        assert_eq!(
            diagnostic_source
                .source()
                .expect("underlying source")
                .to_string(),
            "root cause"
        );
    }

    #[test]
    fn typed_panic_keeps_the_panicked_task_identity() {
        let err = BatchFailures::settle(
            1,
            1,
            vec![TaskFailure::panicked(
                "bison",
                WrightError::diagnostic(Diagnostic::new("stage 'compile' panicked")),
            )],
        )
        .unwrap_err();
        let WrightError::Diagnostic(diagnostic) = err else {
            panic!("expected typed diagnostic, got {err:?}");
        };
        assert!(
            diagnostic
                .diagnostic
                .notes
                .iter()
                .any(|note| note == "task 'bison' panicked"),
            "{:?}",
            diagnostic.diagnostic.notes
        );
    }

    #[test]
    fn typed_single_failure_promotes_package_headline() {
        let error = BatchFailures::settle(
            1,
            1,
            vec![TaskFailure::failed(
                "zlib",
                WrightError::diagnostic(
                    Diagnostic::new("failed to build package `zlib` in phase `compile`")
                        .note("stage 'compile' failed with exit code 1"),
                ),
            )],
        )
        .unwrap_err();
        assert!(error.to_string().starts_with("failed to build package"));
        let lines =
            crate::util::diagnostic::format_failure_report(&error, std::path::Path::new("/log"));
        assert!(lines[0].contains("failed to build package"), "{lines:?}");
        assert!(
            lines.iter().any(|line| line.contains("task 'zlib' failed")),
            "{lines:?}"
        );
    }

    #[test]
    fn settle_with_multiple_failures_aggregates() {
        let err = BatchFailures::settle(2, 3, vec![failure("a"), failure("b")]).unwrap_err();
        let WrightError::BatchFailures(batch) = err else {
            panic!("expected BatchFailures, got {err:?}");
        };
        assert_eq!(batch.batch_num, 2);
        assert_eq!(batch.total_batches, 3);
        assert_eq!(batch.failures.len(), 2);
        assert_eq!(batch.to_string(), "2 tasks failed in batch 2/3");
    }

    #[test]
    fn batch_failures_display_omits_batch_numbers_for_single_batch_plans() {
        let batch = BatchFailures {
            batch_num: 1,
            total_batches: 1,
            failures: vec![failure("a"), failure("b")],
        };
        assert_eq!(batch.to_string(), "2 tasks failed");
    }
}
