//! Plan manifest parsing, validation, and filesystem discovery.

mod checksum;
pub mod discovery;
pub mod error;
pub mod lint;
pub mod manifest;
pub mod repo;
pub mod variables;

pub use discovery::{Catalog, FolioEntry, PlanEntry, PlanIndex, RepoIssue};
pub use error::{PlanError, Result};
pub use lint::{LintDiagnostic, LintLevel, lint_manifest, lint_plan, lint_repository};
pub use manifest::PlanManifest;
pub use repo::{PlanRoot, RepoConfig, RepoLayout, shard_for};
