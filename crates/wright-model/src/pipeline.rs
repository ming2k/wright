//! Domain primitives for resolution classification, causal dependency chains,
//! and macro-pipeline execution states (ADR-0061).

use std::fmt;

/// Built-in forge stages used when a plan does not declare a custom order.
pub const DEFAULT_PIPELINE_STAGES: &[&str] =
    &["prepare", "configure", "compile", "check", "staging"];

/// Top-level subgroup inside the `Resolving dependencies` report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ResolutionGroup {
    /// Explicitly requested plans on the CLI or folio.
    Targets,
    /// Forward dependencies pulled in to satisfy `Targets`.
    Dependencies,
    /// Installed reverse dependents pulled in to preserve ABI/inline consistency.
    Dependents,
}

impl ResolutionGroup {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Targets => "Targets",
            Self::Dependencies => "Dependencies",
            Self::Dependents => "Dependents",
        }
    }
}

/// How a plan will be materialized when execution starts (ADR-0062).
///
/// The route is resolved before the confirmation prompt so the operator can see
/// whether a plan will be restored from an already-sealed part or built from
/// source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InstallRoute {
    /// A sealed part for the plan's exact build closure is already in the
    /// content-addressed store; execution restores it (`restore -> deploy`).
    Cached,
    /// No usable part exists; execution fetches, builds, seals, and deploys
    /// (`fetch -> build -> seal -> deploy`).
    Source,
}

impl InstallRoute {
    /// Label rendered in the `route` column of `Resolving dependencies`.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Cached => "cached",
            Self::Source => "source",
        }
    }
}

impl fmt::Display for InstallRoute {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Causal explanation for why a plan entered the resolved execution set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CausalOrigin {
    /// Explicitly requested target.
    Target,
    /// Target or dependency selected because its plan directory drifted from the deployed snapshot.
    PlanDrift,
    /// Forward dependency chain anchored at an explicit target and ending at the direct parent.
    ///
    /// Example: `vec!["curl", "openssl", "c-ares"]` renders as `from curl -> .. -> c-ares`
    /// in normal mode and `from curl -> openssl -> c-ares` in verbose mode.
    DependencyChain(Vec<String>),
    /// Reverse link-dependency rebuild chain anchored at the upstream trigger and ending at
    /// the direct link dependency of this dependent.
    LinksChain(Vec<String>),
    /// Reverse static/inline rebuild triggered by an upstream plan.
    InlinedInto(String),
}

impl CausalOrigin {
    /// Format the causal origin for the 3rd column of `Resolving dependencies`.
    ///
    /// When `verbose` is `false`, chains with more than 2 nodes elide interior hops
    /// as `<first> -> .. -> <last>`.
    pub fn format(&self, verbose: bool) -> String {
        match self {
            Self::Target => String::new(),
            Self::PlanDrift => "plan drift".to_string(),
            Self::DependencyChain(chain) => {
                if chain.is_empty() {
                    String::new()
                } else {
                    format!("from {}", format_hop_chain(chain, verbose))
                }
            }
            Self::LinksChain(chain) => {
                if chain.is_empty() {
                    String::new()
                } else {
                    format!("links {}", format_hop_chain(chain, verbose))
                }
            }
            Self::InlinedInto(upstream) => format!("inlined into {upstream}"),
        }
    }
}

/// Format a causal hop chain using 2-anchor elision (`first -> .. -> last`) unless `verbose` is true.
pub fn format_hop_chain(chain: &[String], verbose: bool) -> String {
    match chain.len() {
        0 => String::new(),
        1 => chain[0].clone(),
        2 => format!("{} -> {}", chain[0], chain[1]),
        _ if verbose => chain.join(" -> "),
        n => format!("{} -> .. -> {}", chain[0], chain[n - 1]),
    }
}

/// Format a version display string for `Resolving dependencies` (ADR-0061).
///
/// New installs (`None`) and same-version rebuilds (`Some(v)` where `v == new_version`)
/// return `<new_version>` without `none ->` or redundant `<v> -> <v>`.
/// Version changes return `<old_version> -> <new_version>`.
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

/// Macro-lifecycle nodes rendered horizontally in the `Executing` viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PipelineNode {
    Fetch,
    Restore,
    Build,
    Seal,
    Deploy,
}

impl PipelineNode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Fetch => "fetch",
            Self::Restore => "restore",
            Self::Build => "build",
            Self::Seal => "seal",
            Self::Deploy => "deploy",
        }
    }

    /// Standard 4-node chain for building and deploying a plan from source.
    pub const SOURCE_INSTALL_CHAIN: &'static [PipelineNode] = &[
        PipelineNode::Fetch,
        PipelineNode::Build,
        PipelineNode::Seal,
        PipelineNode::Deploy,
    ];

    /// Standard 2-node chain for restoring a cached archive and deploying it.
    pub const CACHED_INSTALL_CHAIN: &'static [PipelineNode] =
        &[PipelineNode::Restore, PipelineNode::Deploy];

    /// 3-node chain for `wright build --seal`.
    pub const BUILD_AND_SEAL_CHAIN: &'static [PipelineNode] =
        &[PipelineNode::Fetch, PipelineNode::Build, PipelineNode::Seal];

    /// 2-node chain for `wright build`.
    pub const BUILD_ONLY_CHAIN: &'static [PipelineNode] =
        &[PipelineNode::Fetch, PipelineNode::Build];

    /// 1-node chain for `wright build --fetch`.
    pub const FETCH_ONLY_CHAIN: &'static [PipelineNode] = &[PipelineNode::Fetch];
}

impl fmt::Display for PipelineNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Terminal outcome of a plan in the `Executing` and `Summary` stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlanOutcome {
    Built,
    Restored,
    Rebuilt,
    Inhibited,
    Failed,
    Blocked,
}

impl PlanOutcome {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Built => "built",
            Self::Restored => "restored",
            Self::Rebuilt => "rebuilt",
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
    fn causal_origin_elides_deep_chains_unless_verbose() {
        let one = CausalOrigin::DependencyChain(vec!["curl".into()]);
        assert_eq!(one.format(false), "from curl");

        let two = CausalOrigin::DependencyChain(vec!["curl".into(), "openssl".into()]);
        assert_eq!(two.format(false), "from curl -> openssl");

        let three =
            CausalOrigin::DependencyChain(vec!["curl".into(), "openssl".into(), "perl".into()]);
        assert_eq!(three.format(false), "from curl -> .. -> perl");
        assert_eq!(three.format(true), "from curl -> openssl -> perl");

        let rdep = CausalOrigin::LinksChain(vec!["openssl".into(), "curl".into(), "git".into()]);
        assert_eq!(rdep.format(false), "links openssl -> .. -> git");
        assert_eq!(rdep.format(true), "links openssl -> curl -> git");
    }
}
