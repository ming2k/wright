use tracing::debug;

use crate::error::{Diagnostic, Result, WrightError};
use crate::foundry::variables;
use crate::util::checksum;
use wright_plan::manifest::{PlanManifest, Source};

use super::{Charge, source_cache_filename};

impl Charge {
    // ------------------------------------------------------------------
    // Verify
    // ------------------------------------------------------------------

    pub(super) async fn verify(&self, manifest: &PlanManifest) -> Result<()> {
        for (i, source) in manifest.sources.entries.iter().enumerate() {
            let http = match source {
                Source::Http(h) => h,
                _ => {
                    debug!("Skipping verification for non-HTTP source {}", i);
                    continue;
                }
            };
            if http.sha256 == "SKIP" {
                debug!("Skipping verification for HTTP source {} (SKIP)", i);
                continue;
            }
            let processed_url = variables::process_uri(&http.url, manifest);
            let filename = http
                .r#as
                .clone()
                .unwrap_or_else(|| source_cache_filename(&manifest.metadata.name, &processed_url));
            let path = self.cache_dir.join(&filename);
            let _span = crate::cli_span!("Verifying", "{} ({})", filename, manifest.metadata.name);
            if tokio::fs::metadata(&path).await.is_err() {
                return Err(WrightError::diagnostic(
                    Diagnostic::new(format!("failed to verify source `{filename}`"))
                        .location(&path)
                        .note("the cached source file is missing")
                        .help("re-fetch the source with `wright clean --sources` or a cold build"),
                ));
            }
            let actual_hash = checksum::sha256_file(&path).map_err(|error| {
                WrightError::diagnostic_with_source(
                    Diagnostic::new(format!("failed to verify source `{filename}`"))
                        .location(&path)
                        .note("could not read the cached source file")
                        .help("check source-cache permissions and re-fetch the source"),
                    error,
                )
            })?;
            if actual_hash != http.sha256 {
                return Err(WrightError::diagnostic(
                    Diagnostic::new(format!("failed to verify integrity of `{filename}`"))
                        .location(&path)
                        .note(format!("expected: {}", http.sha256))
                        .note(format!("  actual: {}", actual_hash))
                        .help(
                            "try running `wright clean --sources` to re-fetch corrupted archives",
                        ),
                ));
            }
            debug!("Verified source: {}", filename);
        }
        Ok(())
    }
}
