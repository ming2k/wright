//! Domain primitives for transaction previews, causal explanations, and
//! execution lifecycle states (ADR-0068).

use std::fmt;

/// Built-in forge stages used when a plan does not declare a custom order.
pub const DEFAULT_PIPELINE_STAGES: &[&str] =
    &["prepare", "configure", "compile", "check", "staging"];

/// Classification of a plan inside a resolved transaction (used for ordering
/// and styling explicit targets vs dependencies/dependents).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ResolutionGroup {
    /// Explicitly requested plans on the CLI or folio.
    Targets,
    /// Forward dependencies pulled in to satisfy `Targets`.
    Dependencies,
    /// Installed reverse dependents pulled in to preserve ABI/inline consistency.
    Dependents,
}

/// Dependency domain recorded on a forward dependency edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DepKind {
    Build,
    Runtime,
    Link,
}

impl DepKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::Runtime => "runtime",
            Self::Link => "link",
        }
    }

    /// Priority rank used when a parent depends on a child across multiple
    /// domains (`link > runtime > build`).
    const fn rank(self) -> u8 {
        match self {
            Self::Build => 1,
            Self::Runtime => 2,
            Self::Link => 3,
        }
    }

    pub const fn stronger(self, other: Self) -> Self {
        if self.rank() >= other.rank() {
            self
        } else {
            other
        }
    }
}

/// Coarse cost category of an [`ExecutionRange`] used for styling and prompt counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RangeKind {
    /// Full build from source (`fetch..deploy`, `fetch..staging`, etc.).
    Build,
    /// Mid-pipeline resume from a valid checkpoint (`compile..deploy`, `seal..deploy`, etc.).
    Resume,
    /// Direct deployment of an already-sealed part (`deploy`).
    Deploy,
}

/// Start-to-end execution range rendered in Column 3 of transaction previews (ADR-0068).
///
/// Uses Wright's standard pipeline step names (`fetch`, `prepare`, `configure`,
/// `compile`, `check`, `staging`, `seal`, `deploy`) with `..` separating start
/// and end, collapsing to a single step name when `start == end`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExecutionRange {
    pub start: String,
    pub end: String,
}

impl ExecutionRange {
    pub fn single(step: impl Into<String>) -> Self {
        let step = step.into();
        Self {
            start: step.clone(),
            end: step,
        }
    }

    pub fn span(start: impl Into<String>, end: impl Into<String>) -> Self {
        Self {
            start: start.into(),
            end: end.into(),
        }
    }

    pub fn deploy_only() -> Self {
        Self::single("deploy")
    }

    pub fn full_install() -> Self {
        Self::span("fetch", "deploy")
    }

    pub fn resume_install(stage: impl Into<String>) -> Self {
        Self::span(stage, "deploy")
    }

    pub fn kind(&self) -> RangeKind {
        if self.start == "deploy" && self.end == "deploy" {
            RangeKind::Deploy
        } else if self.start == "fetch" {
            RangeKind::Build
        } else {
            RangeKind::Resume
        }
    }

    pub fn format(&self) -> String {
        if self.start == self.end {
            self.start.clone()
        } else {
            format!("{}..{}", self.start, self.end)
        }
    }
}

impl fmt::Display for ExecutionRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.format())
    }
}

/// Direct causal explanation for why a plan entered a transaction (ADR-0068).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CausalOrigin {
    /// Explicitly requested target.
    Target,
    /// Target selected because its plan directory changed since deployment.
    PlanDrift,
    /// Forward dependency pulled in directly by `direct_parent` under `kind`,
    /// optionally anchored to the explicit CLI `target` when >1 hop away.
    Dependency {
        kind: DepKind,
        direct_parent: String,
        target: Option<String>,
    },
    /// Reverse link-dependency rebuild triggered by `direct_upstream`,
    /// optionally anchored to the upstream `trigger` when >1 hop away.
    Links {
        direct_upstream: String,
        trigger: Option<String>,
    },
    /// Reverse static/inline rebuild triggered by an upstream plan.
    InlinedInto(String),
}

impl CausalOrigin {
    /// Format the direct causal explanation for Column 4 of transaction previews.
    pub fn format(&self) -> String {
        match self {
            Self::Target => String::new(),
            Self::PlanDrift => "plan changed".to_string(),
            Self::Dependency {
                kind,
                direct_parent,
                target,
            } => {
                if direct_parent.is_empty() {
                    return String::new();
                }
                match target.as_deref() {
                    Some(root) if !root.is_empty() && root != direct_parent => {
                        format!("{} dep of {direct_parent} (for {root})", kind.label())
                    }
                    _ => format!("{} dep of {direct_parent}", kind.label()),
                }
            }
            Self::Links {
                direct_upstream,
                trigger,
            } => {
                if direct_upstream.is_empty() {
                    return String::new();
                }
                match trigger.as_deref() {
                    Some(root) if !root.is_empty() && root != direct_upstream => {
                        format!("links {direct_upstream} (for {root})")
                    }
                    _ => format!("links {direct_upstream}"),
                }
            }
            Self::InlinedInto(upstream) => {
                if upstream.is_empty() {
                    String::new()
                } else {
                    format!("inlines {upstream}")
                }
            }
        }
    }
}

/// Format a version display string for transaction previews (ADR-0068).
///
/// New installs (`None`) and same-version rebuilds (`Some(v)` where `v == new_version`)
/// return `<new_version>` without `none ->` or redundant `<v> -> <v>`.
/// Version changes (upgrades or downgrades) return `<old_version> -> <new_version>`.
pub fn format_version_transition(old_version: Option<&str>, new_version: &str) -> String {
    match old_version.map(str::trim) {
        Some(old)
            if !old.is_empty() && old != "-" && old != "none" && old != new_version.trim() =>
        {
            format!("{old} -> {}", new_version.trim())
        }
        _ => new_version.trim().to_string(),
    }
}

/// Macro-lifecycle nodes displayed in the live deck and non-TTY stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PipelineNode {
    Fetch,
    Build,
    Seal,
    Deploy,
}

impl PipelineNode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Fetch => "fetch",
            Self::Build => "build",
            Self::Seal => "seal",
            Self::Deploy => "deploy",
        }
    }

    /// Priority used when the live deck exceeds its terminal height cap
    /// (`deploy > seal > build > fetch`).
    pub const fn display_priority(self) -> u8 {
        match self {
            Self::Deploy => 4,
            Self::Seal => 3,
            Self::Build => 2,
            Self::Fetch => 1,
        }
    }
}

impl fmt::Display for PipelineNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Terminal outcome of a plan in the append-only ledger and closing summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlanOutcome {
    Built,
    Deployed,
    Inhibited,
    Failed,
    Blocked,
}

impl PlanOutcome {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Built => "built",
            Self::Deployed => "deployed",
            Self::Inhibited => "inhibited",
            Self::Failed => "failed",
            Self::Blocked => "blocked",
        }
    }
}

impl fmt::Display for PlanOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_transition_omits_none_and_identical_versions() {
        assert_eq!(format_version_transition(None, "1.3.1-1"), "1.3.1-1");
        assert_eq!(format_version_transition(Some("-"), "1.3.1-1"), "1.3.1-1");
        assert_eq!(
            format_version_transition(Some("none"), "1.3.1-1"),
            "1.3.1-1"
        );
        assert_eq!(
            format_version_transition(Some("1.3.1-1"), "1.3.1-1"),
            "1.3.1-1"
        );
        assert_eq!(
            format_version_transition(Some("1.3.0-1"), "1.3.1-1"),
            "1.3.0-1 -> 1.3.1-1"
        );
    }

    #[test]
    fn execution_range_formats_single_and_spans() {
        assert_eq!(ExecutionRange::deploy_only().format(), "deploy");
        assert_eq!(ExecutionRange::deploy_only().kind(), RangeKind::Deploy);

        assert_eq!(ExecutionRange::full_install().format(), "fetch..deploy");
        assert_eq!(ExecutionRange::full_install().kind(), RangeKind::Build);

        let resumed = ExecutionRange::resume_install("compile");
        assert_eq!(resumed.format(), "compile..deploy");
        assert_eq!(resumed.kind(), RangeKind::Resume);

        assert_eq!(ExecutionRange::span("seal", "deploy").format(), "seal..deploy");
        assert_eq!(ExecutionRange::single("fetch").format(), "fetch");
    }

    #[test]
    fn causal_origin_states_direct_domain_and_parent() {
        assert_eq!(CausalOrigin::Target.format(), "");
        assert_eq!(CausalOrigin::PlanDrift.format(), "plan changed");

        let direct = CausalOrigin::Dependency {
            kind: DepKind::Link,
            direct_parent: "curl".into(),
            target: Some("curl".into()),
        };
        assert_eq!(direct.format(), "link dep of curl");

        let transitive = CausalOrigin::Dependency {
            kind: DepKind::Build,
            direct_parent: "c-ares".into(),
            target: Some("curl".into()),
        };
        assert_eq!(transitive.format(), "build dep of c-ares (for curl)");

        let rdep = CausalOrigin::Links {
            direct_upstream: "curl".into(),
            trigger: Some("curl".into()),
        };
        assert_eq!(rdep.format(), "links curl");

        let deep_rdep = CausalOrigin::Links {
            direct_upstream: "curl".into(),
            trigger: Some("openssl".into()),
        };
        assert_eq!(deep_rdep.format(), "links curl (for openssl)");

        assert_eq!(CausalOrigin::InlinedInto("zlib".into()).format(), "inlines zlib");
    }
}
