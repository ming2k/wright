use reqwest::blocking::Client;
use std::io::{Read, Write};
use std::path::Path;

use crate::error::{Diagnostic, Result, WrightError};
use crate::util::progress;
use wright_part::compression as compress;

const MAX_RETRIES: u32 = 3;

/// Download a file from `url` to `dest` atomically.
///
/// For HTTP(S) downloads, the data is first written to a temporary file in the
/// same directory as `dest`, then renamed into place on success. This prevents
/// partial/corrupt files from being left in the cache when a download is
/// interrupted. HTTP(S) downloads are retried up to `MAX_RETRIES` times on
/// transient network errors.
pub fn download_file(url: &str, dest: &Path, timeout: u64, scope: &str) -> Result<()> {
    let label = progress::source_label(url);
    // Announce the fetch before any network or filesystem operation so a
    // failed attempt still produces the Cargo-style `Fetching` history line.
    let span = crate::cli_span!("Fetching", "{} ({})", label, scope);

    // Ensure the parent directory exists before either a local copy/archive
    // or an HTTP download writes into the source cache.
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            WrightError::diagnostic_with_source(
                fetch_diagnostic(&label)
                    .note("could not create the source cache directory")
                    .help("check cache-directory permissions"),
                error,
            )
        })?;
    }

    if url.starts_with("file://") {
        let path_str = url.trim_start_matches("file://");
        let src_path = Path::new(path_str);

        if !src_path.exists() {
            return Err(WrightError::diagnostic(
                fetch_diagnostic(&label)
                    .location(src_path)
                    .note("the local source path does not exist")
                    .help("fix the source path in plan.toml"),
            ));
        }

        if src_path.is_dir() {
            compress::create_tar_zst(src_path, dest).map_err(|error| {
                WrightError::diagnostic_with_source(
                    fetch_diagnostic(&label)
                        .location(src_path)
                        .note("could not archive the local source directory"),
                    error,
                )
            })?;
        } else {
            std::fs::copy(src_path, dest).map_err(|error| {
                WrightError::diagnostic_with_source(
                    fetch_diagnostic(&label)
                        .location(src_path)
                        .note("could not copy the local source into the cache"),
                    error,
                )
            })?;
        }
        return Ok(());
    }

    let client = Client::builder()
        .user_agent(format!(
            "wright/{} (Linux; {})",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::ARCH
        ))
        .connect_timeout(std::time::Duration::from_secs(timeout))
        .timeout(std::time::Duration::from_secs(timeout))
        .build()
        .map_err(|error| {
            WrightError::diagnostic_with_source(
                fetch_diagnostic(&label)
                    .note("could not create the HTTP client")
                    .help("check the TLS/network configuration"),
                error,
            )
        })?;

    let mut last_err: Option<WrightError> = None;
    for attempt in 1..=MAX_RETRIES {
        match try_download_http(&client, url, dest, &span) {
            Ok(()) => return Ok(()),
            // Fatal errors (e.g. HTTP 404) won't change on retry — fail now.
            Err(Attempt::Fatal(e)) => return Err(e),
            Err(Attempt::Transient(e)) => {
                if attempt < MAX_RETRIES {
                    tracing::warn!(
                        "{} ({}/{}); retrying…",
                        crate::util::diagnostic::flatten_error_causes(&e),
                        attempt,
                        MAX_RETRIES
                    );
                }
                last_err = Some(e);
            }
        }
    }
    Err(last_err.unwrap())
}

/// Outcome of a single download attempt that failed.
enum Attempt {
    /// Transient (connection drop, timeout, 5xx, rate-limit) — worth a retry.
    Transient(WrightError),
    /// Permanent (4xx, redirect page) — retrying cannot help.
    Fatal(WrightError),
}

fn try_download_http(
    client: &Client,
    url: &str,
    dest: &Path,
    span: &tracing::Span,
) -> std::result::Result<(), Attempt> {
    let label = progress::source_label(url);
    let mut response = client.get(url).send().map_err(|error| {
        // A failed send is a connection-level problem: usually transient.
        Attempt::Transient(WrightError::diagnostic_with_source(
            fetch_diagnostic(&label).note(format!("cannot reach {url}")),
            error,
        ))
    })?;

    let status = response.status();
    if !status.is_success() {
        let message = WrightError::diagnostic(
            fetch_diagnostic(&label)
                .note(format!("HTTP {status} for {url}"))
                .help("check that the source URL exists and is reachable"),
        );
        // Retry only on server errors and rate-limiting; 4xx is permanent.
        return Err(
            if status.is_server_error()
                || status == reqwest::StatusCode::REQUEST_TIMEOUT
                || status == reqwest::StatusCode::TOO_MANY_REQUESTS
            {
                Attempt::Transient(message)
            } else {
                Attempt::Fatal(message)
            },
        );
    }

    // Reject HTML responses — this usually means the server returned a
    // redirect/mirror-selection page instead of the actual file (common
    // with SourceForge prdownloads URLs).  This won't change on retry.
    if let Some(content_type) = response.headers().get(reqwest::header::CONTENT_TYPE)
        && let Ok(content_type) = content_type.to_str()
        && content_type.contains("text/html")
    {
        return Err(Attempt::Fatal(WrightError::diagnostic(
            fetch_diagnostic(&label)
                .note(format!("{url} returned an HTML page, not a file"))
                .help("use a direct download URL, not a mirror-selection page"),
        )));
    }

    let total_size = response.content_length().unwrap_or(0);
    progress::record_bytes(span, 0, total_size);

    // Write to a temporary file in the same directory, then rename on success.
    // Local filesystem failures are fatal — a retry of the network won't help.
    let dest_dir = dest.parent().unwrap_or(Path::new("."));
    let tmp_file = tempfile::NamedTempFile::new_in(dest_dir).map_err(|error| {
        Attempt::Fatal(WrightError::diagnostic_with_source(
            fetch_diagnostic(&label)
                .note("could not create a temporary file in the cache directory")
                .help("check cache-directory permissions"),
            error,
        ))
    })?;
    let mut file = tmp_file.as_file().try_clone().map_err(|error| {
        Attempt::Fatal(WrightError::diagnostic_with_source(
            fetch_diagnostic(&label).note("could not open the temporary download file"),
            error,
        ))
    })?;

    let mut downloaded: u64 = 0;
    let mut buffer = [0; 8192];

    loop {
        // A read failure mid-stream is a dropped connection: transient.
        let n = response.read(&mut buffer).map_err(|error| {
            Attempt::Transient(WrightError::diagnostic_with_source(
                fetch_diagnostic(&label)
                    .note(format!("connection interrupted while fetching {url}")),
                error,
            ))
        })?;

        if n == 0 {
            break;
        }

        file.write_all(&buffer[..n]).map_err(|error| {
            Attempt::Fatal(WrightError::diagnostic_with_source(
                fetch_diagnostic(&label).note("could not write the downloaded file to the cache"),
                error,
            ))
        })?;

        downloaded += n as u64;
        progress::record_bytes(span, downloaded, total_size);
    }

    // Atomically move the completed download into place
    tmp_file.persist(dest).map_err(|error| {
        Attempt::Fatal(WrightError::diagnostic_with_source(
            fetch_diagnostic(&label).note("could not move the downloaded file into place"),
            error.error,
        ))
    })?;

    Ok(())
}

fn fetch_diagnostic(label: &str) -> Diagnostic {
    Diagnostic::new(format!("failed to fetch `{label}`"))
        .help("check the source URL, network connectivity, and cache-directory permissions")
}
