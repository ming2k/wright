use std::num::NonZeroU32;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tracing::debug;

use crate::error::{Result, WrightError};
use crate::util::progress;
use wright_part::store::sanitize_cache_filename;

use super::Charge;

impl Charge {
    /// Fetch `git_ref` of `git_url` into a snapshot tarball at `dest`.
    ///
    /// The snapshot holds the checked-out tree of the pinned ref — no git
    /// metadata. Returns the resolved commit id, or `None` when the snapshot
    /// is already cached.
    ///
    /// Fetching is minimal-effort: a shallow fetch of exactly the requested
    /// ref. For 40-character commit hashes, servers that refuse shallow
    /// wants by hash fall back to a full mirror fetch.
    pub(super) fn fetch_git_snapshot(
        &self,
        git_url: &str,
        git_ref: Option<&str>,
        dest: &Path,
        scope: &str,
        submodules: bool,
    ) -> Result<Option<String>> {
        let actual_ref = git_ref.unwrap_or("HEAD");
        // A cold build must re-resolve the ref upstream even if a snapshot for
        // the same (url, ref) exists: the snapshot is a pin, and only a fresh
        // fetch can discover that the named ref moved (ADR-0054, ADR-0057).
        if !self.no_cache && dest.exists() {
            debug!(
                "[{}] git snapshot already cached: {}",
                scope,
                dest.display()
            );
            return Ok(None);
        }

        let label = progress::source_label(git_url);
        std::fs::create_dir_all(&self.cache_dir).map_err(WrightError::IoError)?;
        // Stage the clone next to the cache so the final rename is atomic.
        let tmp = tempfile::tempdir_in(&self.cache_dir).map_err(WrightError::IoError)?;

        if submodules {
            let checkout_dir = tmp.path().join("checkout");
            std::fs::create_dir_all(&checkout_dir).map_err(WrightError::IoError)?;
            self.clone_git_source(git_url, actual_ref, &checkout_dir, scope, true)?;
            let snapshot_tmp = tmp.path().join("snapshot");
            write_directory_snapshot(&checkout_dir, &snapshot_tmp)?;
            std::fs::rename(&snapshot_tmp, dest).map_err(WrightError::IoError)?;
            return Ok(None);
        }

        let mut repo = gix::init_bare(tmp.path().join("repo"))
            .map_err(|e| WrightError::context("git init failed", e))?;
        apply_repo_non_interactive_defaults(&mut repo);

        let resolve_target = if is_commit_hash(actual_ref) {
            let local_ref = local_fetch_ref(actual_ref);
            let shallow = fetch_refs(
                &repo,
                git_url,
                &[format!("+{actual_ref}:{local_ref}")],
                Some(1),
                gix::remote::fetch::Tags::None,
                &label,
                scope,
                self.download_timeout,
            );
            if let Err(e) = shallow {
                if is_terminal_fetch_error(&e) {
                    return Err(e);
                }
                debug!(
                    "[{}] shallow fetch by commit hash failed ({}); falling back to full mirror",
                    scope, e
                );
                fetch_refs(
                    &repo,
                    git_url,
                    &mirror_refspecs(),
                    None,
                    gix::remote::fetch::Tags::All,
                    &label,
                    scope,
                    self.download_timeout,
                )?;
            }
            actual_ref.to_string()
        } else {
            let local_ref = local_fetch_ref(actual_ref);
            fetch_refs(
                &repo,
                git_url,
                &[format!("+{actual_ref}:{local_ref}")],
                Some(1),
                gix::remote::fetch::Tags::None,
                &label,
                scope,
                self.download_timeout,
            )?;
            local_ref
        };

        let id = repo
            .rev_parse_single(resolve_target.as_str())
            .map_err(|e| {
                WrightError::context(format!("failed to resolve git ref '{actual_ref}'"), e)
            })?;
        let object = id
            .object()
            .map_err(|e| WrightError::context("failed to load git object", e))?;
        let commit_id = object
            .clone()
            .peel_to_commit()
            .map_err(|e| WrightError::context("failed to load git commit", e))?
            .id;
        let tree = object
            .peel_to_tree()
            .map_err(|e| WrightError::context("failed to load git tree", e))?;

        let snapshot_tmp = tmp.path().join("snapshot");
        write_tree_snapshot(&repo, tree.id, &snapshot_tmp)?;
        std::fs::rename(&snapshot_tmp, dest).map_err(WrightError::IoError)?;
        Ok(Some(commit_id.to_string()))
    }

    /// Clone `git_ref` of `git_url` into `dest` as a real working repository.
    ///
    /// Backs sources with `git_metadata = true`: the build runs git commands
    /// in the source tree (e.g. `git submodule update --init`). Such sources
    /// bypass the source cache and always fetch from upstream.
    pub(super) fn clone_git_source(
        &self,
        git_url: &str,
        git_ref: &str,
        dest: &Path,
        scope: &str,
        submodules: bool,
    ) -> Result<()> {
        let label = progress::source_label(git_url);
        // Commit hashes cannot be fetched shallow everywhere, so they get a
        // full mirror; named refs are shallow-fetched into a private ref.
        let uses_private_ref = !is_commit_hash(git_ref);
        let checkout_ref = if uses_private_ref {
            local_fetch_ref(git_ref)
        } else {
            git_ref.to_string()
        };
        let mut repo =
            gix::init(dest).map_err(|e| WrightError::context("local git init failed", e))?;
        apply_repo_non_interactive_defaults(&mut repo);
        // A mirror fetch writes refs/heads/*, which triggers reflog writes in
        // the non-bare worktree repo. Reflog entries need a committer identity,
        // and there usually is none configured when running under sudo —
        // without a fallback the fetch aborts its ref transaction after the
        // pack was already received.
        repo.committer_or_set_generic_fallback()
            .map_err(|e| WrightError::context("git identity setup failed", e))?;
        let (refspecs, tags, depth) = if uses_private_ref {
            (
                vec![format!("+{git_ref}:{checkout_ref}")],
                gix::remote::fetch::Tags::None,
                Some(1),
            )
        } else {
            // Mirror heads and tags so that branch names, tag names, and
            // arbitrary commit hashes all resolve locally.
            (mirror_refspecs(), gix::remote::fetch::Tags::All, None)
        };
        fetch_refs(
            &repo,
            git_url,
            &refspecs,
            depth,
            tags,
            &label,
            scope,
            self.download_timeout,
        )?;

        let id = repo
            .rev_parse_single(checkout_ref.as_str())
            .map_err(|e| WrightError::context(format!("failed to resolve ref {git_ref}"), e))?;
        let tree = id
            .object()
            .map_err(|e| WrightError::context("failed to load git object", e))?
            .peel_to_tree()
            .map_err(|e| WrightError::context("failed to load git tree", e))?;
        let mut index = repo
            .index_from_tree(&tree.id)
            .map_err(|e| WrightError::context("failed to build git index", e))?;
        let mut checkout_options = repo
            .checkout_options(gix::worktree::stack::state::attributes::Source::IdMapping)
            .map_err(|e| WrightError::context("git checkout setup failed", e))?;
        checkout_options.destination_is_initially_empty = true;
        let interrupt = AtomicBool::new(false);
        gix::worktree::state::checkout(
            &mut index,
            dest,
            repo.objects
                .clone()
                .into_arc()
                .map_err(|e| WrightError::context("git object store error", e))?,
            &gix::progress::Discard,
            &gix::progress::Discard,
            &interrupt,
            checkout_options,
        )
        .map_err(|e| WrightError::context("git checkout failed", e))?;
        index
            .write(Default::default())
            .map_err(|e| WrightError::context("failed to write git index", e))?;
        let head_target = match repo.try_find_reference(&checkout_ref) {
            Ok(Some(reference)) => gix::refs::Target::Symbolic(reference.name().to_owned()),
            Ok(None) | Err(_) => gix::refs::Target::Object(id.detach()),
        };
        repo.edit_reference(gix::refs::transaction::RefEdit {
            change: gix::refs::transaction::Change::Update {
                log: gix::refs::transaction::LogChange::default(),
                expected: gix::refs::transaction::PreviousValue::Any,
                new: head_target,
            },
            name: "HEAD".try_into().expect("HEAD is a valid reference name"),
            deref: false,
        })
        .map_err(|e| WrightError::context("failed to update HEAD", e))?;

        if submodules {
            let _span = crate::cli_span!("Submodules", "{} ({})", label, scope);
            run_git_submodule_update(dest, scope, self.download_timeout)?;
        }
        Ok(())
    }
}

/// Run `git submodule update --init --recursive` inside `dest`.
///
/// The child's stdout/stderr are piped and forwarded line-by-line into the
/// structured log instead of the terminal, so git's raw "Cloning into …" /
/// "registered for path …" chatter never tears the live aggregate row. When
/// the command fails, the stderr tail rides along in the error message so
/// the cause stays visible without a log-file dive.
fn run_git_submodule_update(dest: &Path, scope: &str, timeout_secs: u64) -> Result<()> {
    let mut cmd = std::process::Command::new("git");
    cmd.args(["submodule", "update", "--init", "--recursive"])
        .current_dir(dest)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    if std::env::var_os("GIT_TERMINAL_PROMPT").is_none() {
        cmd.env("GIT_TERMINAL_PROMPT", "0");
    }
    if std::env::var_os("GIT_SSH_COMMAND").is_none() {
        cmd.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| WrightError::context("failed to execute git submodule update", e))?;

    let stdout = forward_output_lines(child.stdout.take(), scope);
    let stderr = forward_output_lines(child.stderr.take(), scope);

    let start = std::time::Instant::now();
    let timeout = std::time::Duration::from_secs(timeout_secs.max(1));
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout.join();
                    let _ = stderr.join();
                    return Err(WrightError::NetworkError(format!(
                        "git submodule update timed out after {timeout_secs}s\n  \
                         If a submodule is a private repository requiring authentication, verify your credentials and network connection."
                    )));
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(e) => {
                let _ = stdout.join();
                let _ = stderr.join();
                return Err(WrightError::context(
                    "failed to wait for git submodule update",
                    e,
                ));
            }
        }
    };
    let _ = stdout.join();
    let stderr_lines = stderr.join().unwrap_or_default();

    if !status.success() {
        let code = status.code().unwrap_or(1);
        let start = stderr_lines.len().saturating_sub(10);
        let detail = stderr_lines[start..].join("\n");
        let is_auth = detail.contains("Permission denied")
            || detail.contains("Authentication failed")
            || detail.contains("terminal prompts disabled")
            || detail.contains("could not read Username")
            || detail.contains("Repository not found");
        let hint = if is_auth {
            "\nHint: If submodules include private repositories, ensure credentials or SSH keys with ssh-agent are configured."
        } else {
            ""
        };
        return Err(WrightError::ForgeError(if detail.is_empty() {
            format!("git submodule update failed with exit code {code}{hint}")
        } else {
            format!("git submodule update failed with exit code {code}:\n{detail}{hint}")
        }));
    }
    Ok(())
}

/// Drain a piped child stream on its own thread, forwarding each line to
/// the file log — INFO events without a `verb` field never reach the CLI
/// (see `util::logging::CliOutputLayer`). Returns the captured lines.
fn forward_output_lines(
    stream: Option<impl std::io::Read + Send + 'static>,
    scope: &str,
) -> std::thread::JoinHandle<Vec<String>> {
    use std::io::BufRead;

    let scope = scope.to_string();
    std::thread::spawn(move || {
        let mut captured = Vec::new();
        let Some(stream) = stream else {
            return captured;
        };
        for line in std::io::BufReader::new(stream).lines() {
            let Ok(line) = line else { break };
            let line = line.trim_end().to_string();
            if line.is_empty() {
                continue;
            }
            tracing::info!(event = "git.submodule", scope = %scope, "{line}");
            captured.push(line);
        }
        captured
    })
}

/// Configure the repository to run non-interactively so fetching never blocks
/// waiting for credentials or host confirmation on `/dev/tty`.
fn apply_repo_non_interactive_defaults(repo: &mut gix::Repository) {
    let mut config = repo.config_snapshot_mut();
    let _ = config.set_value(
        &gix::config::tree::gitoxide::Credentials::TERMINAL_PROMPT,
        "false",
    );
    if std::env::var_os("GIT_SSH_COMMAND").is_none() {
        let _ = config.set_value(
            &gix::config::tree::Core::SSH_COMMAND,
            "ssh -o BatchMode=yes",
        );
    }
}

/// Check if a git error is an authentication failure, private repository 404,
/// or timeout so that fallback full-mirror fetches can be skipped immediately.
fn is_terminal_fetch_error(err: &WrightError) -> bool {
    let msg = err.to_string();
    msg.contains("authentication required")
        || msg.contains("repository not found")
        || msg.contains("timed out")
}

/// Flatten an error and all its sources into a single descriptive string.
fn full_error_text(err: &(dyn std::error::Error + 'static)) -> String {
    let mut parts = Vec::new();
    let mut cur = Some(err);
    while let Some(node) = cur {
        let s = node.to_string();
        if !s.is_empty() {
            parts.push(s);
        }
        cur = node.source();
    }
    parts.join(": ")
}

/// Map low-level git fetch errors to clear, actionable WrightErrors with
/// guidance for private repositories.
fn map_git_error(
    err: &(dyn std::error::Error + 'static),
    git_url: &str,
    action: &str,
) -> WrightError {
    let err_str = full_error_text(err);
    let is_auth = err_str.contains("401")
        || err_str.contains("403")
        || err_str.contains("IdentityMissing")
        || err_str.contains("Failed to obtain credentials")
        || err_str.contains("Permission denied")
        || err_str.contains("permission denied")
        || err_str.contains("publickey")
        || err_str.contains("Host key verification failed")
        || err_str.contains("Authentication failed")
        || err_str.contains("authentication failed")
        || err_str.contains("terminal prompts disabled");

    if is_auth {
        WrightError::ForgeError(format!(
            "failed to {action} git repository '{git_url}': authentication required or access denied\n  \
             If this is a private repository, ensure valid credentials or SSH keys are configured:\n    \
             • For HTTPS: configure git credential helpers or use a token (e.g. https://<token>@host/...)\n    \
             • For SSH: ensure your SSH key is added to ssh-agent ('ssh-add') and authorized on the remote host"
        ))
    } else if err_str.contains("404") {
        WrightError::ForgeError(format!(
            "failed to {action} git repository '{git_url}': repository not found (HTTP 404)\n  \
             Note: If this is a private repository, the server may return 404 when unauthenticated. Ensure valid credentials or SSH keys are configured."
        ))
    } else {
        WrightError::context(
            format!("failed to {action} git repository '{git_url}'"),
            err_str,
        )
    }
}

/// Fetch the given refspecs from `git_url` into `repo`.
fn fetch_refs(
    repo: &gix::Repository,
    git_url: &str,
    refspec_strings: &[String],
    depth: Option<u32>,
    tags: gix::remote::fetch::Tags,
    label: &str,
    scope: &str,
    timeout_secs: u64,
) -> Result<()> {
    // An anonymous remote is enough: the fetch is driven by explicit
    // refspecs, nothing is persisted in the repo config.
    let remote = repo
        .remote_at(git_url)
        .map_err(|e| WrightError::context("git remote setup failed", e))?;
    let remote = remote.with_fetch_tags(tags);
    let extra_refspecs: Vec<gix::refspec::RefSpec> = refspec_strings
        .iter()
        .map(|spec| {
            gix::refspec::parse(spec.as_str().into(), gix::refspec::parse::Operation::Fetch)
                .map(|r| r.to_owned())
        })
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| WrightError::context("invalid git refspec", e))?;

    let git_span = crate::cli_span!("Fetching", "{} ({})", label, scope);
    let mut fetch_progress = FetchProgress::new(git_span.clone());
    let interrupt = Arc::new(AtomicBool::new(false));
    let done = Arc::new(AtomicBool::new(false));

    let interrupt_watchdog = interrupt.clone();
    let done_watchdog = done.clone();
    let timeout_duration = std::time::Duration::from_secs(timeout_secs.max(1));
    let watchdog = std::thread::Builder::new()
        .name("git-fetch-watchdog".into())
        .spawn(move || {
            let start = std::time::Instant::now();
            while !done_watchdog.load(Ordering::Relaxed) {
                if start.elapsed() >= timeout_duration {
                    interrupt_watchdog.store(true, Ordering::Relaxed);
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        });

    let connection = match remote.connect(gix::remote::Direction::Fetch) {
        Ok(c) => c,
        Err(e) => {
            done.store(true, Ordering::Relaxed);
            if let Ok(handle) = watchdog {
                let _ = handle.join();
            }
            if interrupt.load(Ordering::Relaxed) {
                return Err(WrightError::NetworkError(format!(
                    "timed out after {timeout_secs}s while fetching git repository '{git_url}'\n  \
                     If this is a private repository requiring authentication, verify your credentials and network connection."
                )));
            }
            return Err(map_git_error(&e, git_url, "connect to"));
        }
    };

    let mut prepare = match connection.prepare_fetch(
        &mut fetch_progress,
        gix::remote::ref_map::Options {
            extra_refspecs,
            ..Default::default()
        },
    ) {
        Ok(p) => p,
        Err(e) => {
            done.store(true, Ordering::Relaxed);
            if let Ok(handle) = watchdog {
                let _ = handle.join();
            }
            if interrupt.load(Ordering::Relaxed) {
                return Err(WrightError::NetworkError(format!(
                    "timed out after {timeout_secs}s while fetching git repository '{git_url}'\n  \
                     If this is a private repository requiring authentication, verify your credentials and network connection."
                )));
            }
            return Err(map_git_error(&e, git_url, "prepare fetch for"));
        }
    };

    if let Some(d) = depth
        && d > 0
        && let Some(depth) = NonZeroU32::new(d)
    {
        prepare = prepare.with_shallow(gix::remote::fetch::Shallow::DepthAtRemote(depth));
    }
    let fetch_result = prepare.receive(&mut fetch_progress, &interrupt);
    drop(git_span);

    done.store(true, Ordering::Relaxed);
    if let Ok(handle) = watchdog {
        let _ = handle.join();
    }

    if interrupt.load(Ordering::Relaxed) {
        return Err(WrightError::NetworkError(format!(
            "timed out after {timeout_secs}s while fetching git repository '{git_url}'\n  \
             If this is a private repository requiring authentication, verify your credentials and network connection."
        )));
    }

    fetch_result.map_err(|e| map_git_error(&e, git_url, "fetch from"))?;
    Ok(())
}

/// Write a git tree as a `.tar.zst` snapshot: plain file entries only, no git
/// metadata. Submodule pins (gitlinks) carry no content and are skipped.
/// Entry order follows the tree and mtimes are zeroed, so the same commit
/// always produces the same snapshot.
fn write_tree_snapshot(repo: &gix::Repository, tree: gix::ObjectId, out: &Path) -> Result<()> {
    let file = std::fs::File::create(out).map_err(WrightError::IoError)?;
    let encoder = zstd::Encoder::new(file, 3)
        .map_err(|e| WrightError::context("zstd encoder init failed", e))?;
    let mut builder = tar::Builder::new(encoder);
    write_tree_entries(repo, tree, Path::new(""), &mut builder)?;
    let encoder = builder
        .into_inner()
        .map_err(|e| WrightError::context("tar finish failed", e))?;
    encoder
        .finish()
        .map_err(|e| WrightError::context("zstd finish failed", e))?;
    Ok(())
}

fn write_tree_entries(
    repo: &gix::Repository,
    tree: gix::ObjectId,
    prefix: &Path,
    builder: &mut tar::Builder<impl std::io::Write>,
) -> Result<()> {
    use gix::objs::tree::EntryKind;

    let tree = repo
        .find_tree(tree)
        .map_err(|e| WrightError::context("failed to load git tree", e))?;
    for entry in tree.iter() {
        let entry = entry.map_err(|e| WrightError::context("failed to decode git tree", e))?;
        let path = prefix.join(os_str_from_bytes(entry.filename()));
        match entry.mode().kind() {
            EntryKind::Blob | EntryKind::BlobExecutable => {
                let blob = repo
                    .find_blob(entry.oid().to_owned())
                    .map_err(|e| WrightError::context("failed to load git blob", e))?;
                let mut header = tar::Header::new_old();
                header.set_entry_type(tar::EntryType::Regular);
                header.set_mode(if entry.mode().kind() == EntryKind::BlobExecutable {
                    0o755
                } else {
                    0o644
                });
                header.set_size(blob.data.len() as u64);
                header.set_mtime(0);
                builder
                    .append_data(&mut header, &path, &blob.data[..])
                    .map_err(|e| WrightError::context("tar append failed", e))?;
            }
            EntryKind::Link => {
                let target = repo
                    .find_blob(entry.oid().to_owned())
                    .map_err(|e| WrightError::context("failed to load git blob", e))?;
                let mut header = tar::Header::new_old();
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_mode(0o777);
                header.set_size(0);
                header.set_mtime(0);
                builder
                    .append_link(
                        &mut header,
                        &path,
                        os_str_from_bytes(target.data.as_slice()),
                    )
                    .map_err(|e| WrightError::context("tar append link failed", e))?;
            }
            EntryKind::Tree => {
                let mut header = tar::Header::new_old();
                header.set_entry_type(tar::EntryType::Directory);
                header.set_mode(0o755);
                header.set_size(0);
                header.set_mtime(0);
                builder
                    .append_data(&mut header, &path, std::io::empty())
                    .map_err(|e| WrightError::context("tar append dir failed", e))?;
                write_tree_entries(repo, entry.oid().to_owned(), &path, builder)?;
            }
            // A gitlink only records another repository's commit — there is
            // no content to snapshot.
            EntryKind::Commit => {}
        }
    }
    Ok(())
}

fn write_directory_snapshot(src_dir: &Path, out_tar_zst: &Path) -> Result<()> {
    let file = std::fs::File::create(out_tar_zst).map_err(WrightError::IoError)?;
    let encoder = zstd::stream::write::Encoder::new(file, 3).map_err(WrightError::IoError)?;
    let mut builder = tar::Builder::new(encoder);

    fn append_dir_recursive(
        base: &Path,
        current: &Path,
        builder: &mut tar::Builder<impl std::io::Write>,
    ) -> Result<()> {
        for entry in std::fs::read_dir(current).map_err(WrightError::IoError)? {
            let entry = entry.map_err(WrightError::IoError)?;
            let path = entry.path();
            let file_name = entry.file_name();
            if file_name == ".git" {
                continue;
            }
            let rel_path = path
                .strip_prefix(base)
                .map_err(|e| WrightError::context("strip prefix failed", e))?;
            let metadata = std::fs::symlink_metadata(&path).map_err(WrightError::IoError)?;
            if metadata.is_symlink() {
                let target = std::fs::read_link(&path).map_err(WrightError::IoError)?;
                let mut header = tar::Header::new_old();
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_mode(0o777);
                header.set_size(0);
                header.set_mtime(0);
                builder
                    .append_link(&mut header, rel_path, &target)
                    .map_err(|e| WrightError::context("tar append link failed", e))?;
            } else if metadata.is_dir() {
                let mut header = tar::Header::new_old();
                header.set_entry_type(tar::EntryType::Directory);
                header.set_mode(0o755);
                header.set_size(0);
                header.set_mtime(0);
                builder
                    .append_data(&mut header, rel_path, std::io::empty())
                    .map_err(|e| WrightError::context("tar append dir failed", e))?;
                append_dir_recursive(base, &path, builder)?;
            } else {
                let mut file = std::fs::File::open(&path).map_err(WrightError::IoError)?;
                let mut header = tar::Header::new_old();
                header.set_entry_type(tar::EntryType::Regular);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let mode = metadata.permissions().mode();
                    header.set_mode(if mode & 0o111 != 0 { 0o755 } else { 0o644 });
                }
                #[cfg(not(unix))]
                header.set_mode(0o644);
                header.set_size(metadata.len());
                header.set_mtime(0);
                builder
                    .append_data(&mut header, rel_path, &mut file)
                    .map_err(|e| WrightError::context("tar append file failed", e))?;
            }
        }
        Ok(())
    }

    append_dir_recursive(src_dir, src_dir, &mut builder)?;
    let encoder = builder
        .into_inner()
        .map_err(|e| WrightError::context("tar finish failed", e))?;
    encoder
        .finish()
        .map_err(|e| WrightError::context("zstd finish failed", e))?;
    Ok(())
}

#[cfg(unix)]
fn os_str_from_bytes(bytes: &[u8]) -> &std::ffi::OsStr {
    std::os::unix::ffi::OsStrExt::from_bytes(bytes)
}

fn mirror_refspecs() -> Vec<String> {
    vec![
        "+refs/heads/*:refs/heads/*".to_string(),
        "+refs/tags/*:refs/tags/*".to_string(),
    ]
}

/// Filename of the snapshot tarball caching one pinned git source tree,
/// derived from the repository URL and the requested ref.
pub(super) fn git_snapshot_filename(git_url: &str, git_ref: &str, submodules: bool) -> String {
    use sha2::{Digest, Sha256};
    let last_segment = git_url.split('/').next_back().unwrap_or("repo");
    let stem = sanitize_cache_filename(last_segment.strip_suffix(".git").unwrap_or(last_segment));
    let mut h = Sha256::new();
    h.update(git_url.as_bytes());
    if submodules {
        h.update(b":submodules");
    }
    let hash = format!("{:x}", h.finalize());
    format!(
        "{}-{}-{}.tar.zst",
        stem,
        sanitize_ref_component(git_ref),
        &hash[..8]
    )
}

/// prodash progress adapter that forwards fetch step counts to the wright
/// span-based progress display. Children (receive, resolve, …) share the
/// parent span but track their own counters, matching the sequential phases
/// of a fetch.
#[derive(Clone)]
struct FetchProgress {
    span: tracing::Span,
    step: Arc<AtomicUsize>,
    max: Arc<AtomicUsize>,
}

impl FetchProgress {
    fn new(span: tracing::Span) -> Self {
        Self {
            span,
            step: Arc::new(AtomicUsize::new(0)),
            max: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn record(&self) {
        progress::record_bytes(
            &self.span,
            self.step.load(Ordering::Relaxed) as u64,
            self.max.load(Ordering::Relaxed) as u64,
        );
    }
}

impl gix::progress::Count for FetchProgress {
    fn set(&self, step: gix::progress::Step) {
        self.step.store(step, Ordering::Relaxed);
        self.record();
    }

    fn step(&self) -> gix::progress::Step {
        self.step.load(Ordering::Relaxed)
    }

    fn inc_by(&self, step: gix::progress::Step) {
        self.step.fetch_add(step, Ordering::Relaxed);
        self.record();
    }

    fn counter(&self) -> gix::progress::StepShared {
        self.step.clone()
    }
}

impl gix::progress::Progress for FetchProgress {
    fn init(&mut self, max: Option<gix::progress::Step>, _unit: Option<gix::progress::Unit>) {
        self.max.store(max.unwrap_or(0), Ordering::Relaxed);
        self.record();
    }

    fn set_max(&mut self, max: Option<gix::progress::Step>) -> Option<gix::progress::Step> {
        let previous = self.max.swap(max.unwrap_or(0), Ordering::Relaxed);
        (previous > 0).then_some(previous)
    }

    fn set_name(&mut self, _name: String) {}

    fn name(&self) -> Option<String> {
        None
    }

    fn id(&self) -> gix::progress::Id {
        gix::progress::UNKNOWN
    }

    fn message(&self, _level: gix::progress::MessageLevel, _message: String) {}
}

impl gix::progress::NestedProgress for FetchProgress {
    type SubProgress = Self;

    fn add_child(&mut self, _name: impl Into<String>) -> Self {
        FetchProgress::new(self.span.clone())
    }

    fn add_child_with_id(&mut self, _name: impl Into<String>, _id: gix::progress::Id) -> Self {
        FetchProgress::new(self.span.clone())
    }
}

fn is_commit_hash(git_ref: &str) -> bool {
    git_ref.len() == 40 && git_ref.chars().all(|c| c.is_ascii_hexdigit())
}

/// Map a requested git ref into a private, path-safe ref namespace.
///
/// Fetches store the single ref they request here instead of mirroring
/// upstream's `refs/heads/*` and `refs/tags/*`. Encoding the ref keeps
/// different refs of the same repo from colliding.
pub(super) fn local_fetch_ref(git_ref: &str) -> String {
    format!("refs/wright/{}", sanitize_ref_component(git_ref))
}

fn sanitize_ref_component(git_ref: &str) -> String {
    git_ref
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use tokio::sync::Semaphore;

    use super::*;
    use crate::config::GlobalConfig;

    /// Create an upstream repository with two commits on its default branch
    /// and a `v1.0.0` tag pointing at the first commit. Returns the upstream
    /// path, the default branch name, and the two commit ids (oldest first).
    fn make_upstream(root: &Path) -> (std::path::PathBuf, String, String, String) {
        let upstream = root.join("upstream");
        let mut repo = gix::init(&upstream).unwrap();
        {
            let mut config = repo.config_snapshot_mut();
            config
                .set_value(&gix::config::tree::User::NAME, "Wright Test")
                .unwrap();
            config
                .set_value(&gix::config::tree::User::EMAIL, "wright@example.invalid")
                .unwrap();
        }
        let mut parents = Vec::<gix::ObjectId>::new();
        let mut commit_ids = Vec::new();
        for (name, contents) in [("a.txt", "one\n"), ("b.txt", "two\n")] {
            let blob_id = repo.write_blob(contents.as_bytes()).unwrap().detach();
            let tree = gix::objs::Tree {
                entries: vec![gix::objs::tree::Entry {
                    mode: gix::objs::tree::EntryKind::Blob.into(),
                    filename: name.into(),
                    oid: blob_id,
                }],
            };
            let tree_id = repo.write_object(&tree).unwrap().detach();
            let commit_id = repo
                .commit("HEAD", format!("add {name}"), tree_id, parents.clone())
                .unwrap();
            parents = vec![commit_id.detach()];
            commit_ids.push(commit_id.to_string());
        }
        let branch = repo
            .head_name()
            .unwrap()
            .expect("born")
            .shorten()
            .to_string();
        repo.reference(
            "refs/tags/v1.0.0",
            gix::ObjectId::from_hex(commit_ids[0].as_bytes()).unwrap(),
            gix::refs::transaction::PreviousValue::Any,
            "test tag",
        )
        .unwrap();
        (upstream, branch, commit_ids.remove(0), commit_ids.remove(0))
    }

    fn test_charge(sources_dir: std::path::PathBuf) -> Charge {
        let mut config = GlobalConfig::default();
        config.general.source_dir = sources_dir;
        Charge::new(&config, Arc::new(Semaphore::new(1)))
    }

    /// Read a snapshot tarball back into (path, contents) pairs.
    fn read_snapshot(path: &Path) -> Vec<(String, String)> {
        let file = std::fs::File::open(path).unwrap();
        let decoder = zstd::Decoder::new(file).unwrap();
        let mut archive = tar::Archive::new(decoder);
        let mut entries = Vec::new();
        for entry in archive.entries().unwrap() {
            let mut entry = entry.unwrap();
            if entry.header().entry_type() != tar::EntryType::Regular {
                continue;
            }
            let path = entry.path().unwrap().to_string_lossy().into_owned();
            let mut contents = String::new();
            std::io::Read::read_to_string(&mut entry, &mut contents).unwrap();
            entries.push((path, contents));
        }
        entries
    }

    #[test]
    fn snapshot_fetch_creates_tarball_for_tag_ref() {
        let root = tempfile::tempdir().unwrap();
        let (upstream, _branch, first, _tip) = make_upstream(root.path());
        let sources_dir = root.path().join("sources");
        std::fs::create_dir_all(&sources_dir).unwrap();
        let charge = test_charge(sources_dir.clone());

        let url = upstream.to_str().unwrap();
        let dest = sources_dir.join(git_snapshot_filename(url, "v1.0.0", false));
        let commit = charge
            .fetch_git_snapshot(url, Some("v1.0.0"), &dest, "test", false)
            .unwrap()
            .expect("fresh fetch reports the commit");
        assert_eq!(commit, first);

        let entries = read_snapshot(&dest);
        assert_eq!(
            entries,
            vec![("a.txt".to_string(), "one\n".to_string())],
            "snapshot should hold exactly the tagged tree"
        );
    }

    #[test]
    fn snapshot_fetch_falls_back_to_full_mirror_for_commit_hash() {
        let root = tempfile::tempdir().unwrap();
        let (upstream, _branch, first, _tip) = make_upstream(root.path());
        let sources_dir = root.path().join("sources");
        std::fs::create_dir_all(&sources_dir).unwrap();
        let charge = test_charge(sources_dir.clone());

        let url = upstream.to_str().unwrap();
        let dest = sources_dir.join(git_snapshot_filename(url, &first, false));
        let commit = charge
            .fetch_git_snapshot(url, Some(&first), &dest, "test", false)
            .unwrap()
            .expect("fresh fetch reports the commit");
        assert_eq!(commit, first);

        let entries = read_snapshot(&dest);
        assert_eq!(
            entries,
            vec![("a.txt".to_string(), "one\n".to_string())],
            "snapshot should hold exactly the pinned tree"
        );
    }

    /// A named-ref snapshot is a pin: a warm fetch keeps it even after the ref
    /// moves, and only a cold fetch re-resolves the ref (ADR-0054, ADR-0057).
    #[test]
    fn snapshot_refresh_re_resolves_a_moved_named_ref() {
        let root = tempfile::tempdir().unwrap();
        let (upstream, _branch, first, tip) = make_upstream(root.path());
        let sources_dir = root.path().join("sources");
        std::fs::create_dir_all(&sources_dir).unwrap();

        let mut repo = gix::open(&upstream).unwrap();
        repo.committer_or_set_generic_fallback().unwrap();
        repo.reference(
            "refs/heads/refresh-test",
            gix::ObjectId::from_hex(first.as_bytes()).unwrap(),
            gix::refs::transaction::PreviousValue::Any,
            "test ref",
        )
        .unwrap();

        let mut config = GlobalConfig::default();
        config.general.source_dir = sources_dir.clone();
        let warm = Charge::new(&config, Arc::new(Semaphore::new(1)));
        let url = upstream.to_str().unwrap();
        let dest = sources_dir.join(git_snapshot_filename(url, "refresh-test", false));

        warm.fetch_git_snapshot(url, Some("refresh-test"), &dest, "test", false)
            .unwrap();
        assert_eq!(
            read_snapshot(&dest),
            vec![("a.txt".to_string(), "one\n".to_string())]
        );

        repo.reference(
            "refs/heads/refresh-test",
            gix::ObjectId::from_hex(tip.as_bytes()).unwrap(),
            gix::refs::transaction::PreviousValue::Any,
            "move test ref",
        )
        .unwrap();

        // Warm: the cached snapshot still answers, so the moved ref is unseen.
        let commit = warm
            .fetch_git_snapshot(url, Some("refresh-test"), &dest, "test", false)
            .unwrap();
        assert!(commit.is_none());
        assert_eq!(
            read_snapshot(&dest),
            vec![("a.txt".to_string(), "one\n".to_string())]
        );

        // Cold: the ref is re-resolved and the snapshot replaced atomically.
        let cold = Charge::with_no_cache(&config, Arc::new(Semaphore::new(1)), true);
        let commit = cold
            .fetch_git_snapshot(url, Some("refresh-test"), &dest, "test", false)
            .unwrap();
        assert_eq!(commit.as_deref(), Some(tip.as_str()));
        assert_eq!(
            read_snapshot(&dest),
            vec![("b.txt".to_string(), "two\n".to_string())]
        );
    }

    #[test]
    fn snapshot_fetch_skips_existing_snapshot() {
        let root = tempfile::tempdir().unwrap();
        let (upstream, _branch, _first, _tip) = make_upstream(root.path());
        let sources_dir = root.path().join("sources");
        std::fs::create_dir_all(&sources_dir).unwrap();
        let charge = test_charge(sources_dir.clone());

        let url = upstream.to_str().unwrap();
        let dest = sources_dir.join(git_snapshot_filename(url, "v1.0.0", false));
        charge
            .fetch_git_snapshot(url, Some("v1.0.0"), &dest, "test", false)
            .unwrap();

        // The upstream is gone; a cached snapshot must still be usable.
        std::fs::remove_dir_all(&upstream).unwrap();
        let commit = charge
            .fetch_git_snapshot(url, Some("v1.0.0"), &dest, "test", false)
            .unwrap();
        assert!(commit.is_none(), "cached snapshot skips the fetch");
    }

    #[test]
    fn clone_git_source_checks_out_worktree() {
        let root = tempfile::tempdir().unwrap();
        let (upstream, _branch, _first, _tip) = make_upstream(root.path());
        let sources_dir = root.path().join("sources");
        std::fs::create_dir_all(&sources_dir).unwrap();
        let charge = test_charge(sources_dir);

        let dest = root.path().join("work");
        std::fs::create_dir_all(&dest).unwrap();
        charge
            .clone_git_source(upstream.to_str().unwrap(), "v1.0.0", &dest, "test", false)
            .unwrap();

        assert_eq!(
            std::fs::read_to_string(dest.join("a.txt")).unwrap(),
            "one\n"
        );
        assert!(dest.join(".git").exists(), "clone keeps git metadata");
    }

    /// One commit with one file in a fresh repository under `root`; returns
    /// the repo, its default branch name, and the commit id.
    fn make_single_commit_repo(
        root: &Path,
        dir: &str,
        name: &str,
        contents: &str,
    ) -> (gix::Repository, String, gix::ObjectId) {
        let mut repo = gix::init(root.join(dir)).unwrap();
        {
            let mut config = repo.config_snapshot_mut();
            config
                .set_value(&gix::config::tree::User::NAME, "Wright Test")
                .unwrap();
            config
                .set_value(&gix::config::tree::User::EMAIL, "wright@example.invalid")
                .unwrap();
        }
        let blob_id = repo.write_blob(contents.as_bytes()).unwrap().detach();
        let tree = gix::objs::Tree {
            entries: vec![gix::objs::tree::Entry {
                mode: gix::objs::tree::EntryKind::Blob.into(),
                filename: name.into(),
                oid: blob_id,
            }],
        };
        let tree_id = repo.write_object(&tree).unwrap().detach();
        let commit_id = repo
            .commit(
                "HEAD",
                format!("add {name}"),
                tree_id,
                Vec::<gix::ObjectId>::new(),
            )
            .unwrap()
            .detach();
        let branch = repo
            .head_name()
            .unwrap()
            .expect("born")
            .shorten()
            .to_string();
        (repo, branch, commit_id)
    }

    #[test]
    fn clone_git_source_with_submodules_checks_out_submodule_content() {
        let root = tempfile::tempdir().unwrap();
        let (sub_repo, _sub_branch, sub_commit) =
            make_single_commit_repo(root.path(), "sub-upstream", "inner.txt", "sub file\n");

        // Main upstream: `.gitmodules` plus a gitlink pinning the submodule
        // commit.
        let (repo, branch, first_commit) =
            make_single_commit_repo(root.path(), "upstream", "a.txt", "one\n");
        let gitmodules = format!(
            "[submodule \"sub\"]\n\tpath = sub\n\turl = {}\n",
            sub_repo.workdir().unwrap().display()
        );
        let gitmodules_id = repo.write_blob(gitmodules.as_bytes()).unwrap().detach();
        let tree = gix::objs::Tree {
            entries: vec![
                gix::objs::tree::Entry {
                    mode: gix::objs::tree::EntryKind::Blob.into(),
                    filename: ".gitmodules".into(),
                    oid: gitmodules_id,
                },
                gix::objs::tree::Entry {
                    mode: gix::objs::tree::EntryKind::Commit.into(),
                    filename: "sub".into(),
                    oid: sub_commit,
                },
            ],
        };
        let tree_id = repo.write_object(&tree).unwrap().detach();
        repo.commit("HEAD", "add submodule", tree_id, vec![first_commit])
            .unwrap();

        // git refuses the file protocol for submodule clones by default;
        // permit it for this local fixture.
        unsafe { std::env::set_var("GIT_ALLOW_PROTOCOL", "file") };

        let sources_dir = root.path().join("sources");
        std::fs::create_dir_all(&sources_dir).unwrap();
        let charge = test_charge(sources_dir);
        let dest = root.path().join("work");
        std::fs::create_dir_all(&dest).unwrap();
        charge
            .clone_git_source(
                repo.workdir().unwrap().to_str().unwrap(),
                &branch,
                &dest,
                "test",
                true,
            )
            .unwrap();

        assert_eq!(
            std::fs::read_to_string(dest.join("sub/inner.txt")).unwrap(),
            "sub file\n"
        );
    }

    #[test]
    fn clone_git_source_with_submodules_reports_stderr_on_failure() {
        let root = tempfile::tempdir().unwrap();
        let (repo, branch, first_commit) =
            make_single_commit_repo(root.path(), "upstream", "a.txt", "one\n");
        // The submodule URL does not exist: the update must fail, and the
        // error must carry git's own words, not just an exit code.
        let gitmodules =
            "[submodule \"sub\"]\n\tpath = sub\n\turl = /nonexistent/wright-test-sub\n";
        let gitmodules_id = repo.write_blob(gitmodules.as_bytes()).unwrap().detach();
        let tree = gix::objs::Tree {
            entries: vec![
                gix::objs::tree::Entry {
                    mode: gix::objs::tree::EntryKind::Blob.into(),
                    filename: ".gitmodules".into(),
                    oid: gitmodules_id,
                },
                gix::objs::tree::Entry {
                    mode: gix::objs::tree::EntryKind::Commit.into(),
                    filename: "sub".into(),
                    oid: gix::ObjectId::null(gix::hash::Kind::Sha1),
                },
            ],
        };
        let tree_id = repo.write_object(&tree).unwrap().detach();
        repo.commit("HEAD", "add submodule", tree_id, vec![first_commit])
            .unwrap();

        let sources_dir = root.path().join("sources");
        std::fs::create_dir_all(&sources_dir).unwrap();
        let charge = test_charge(sources_dir);
        let dest = root.path().join("work");
        std::fs::create_dir_all(&dest).unwrap();
        let err = charge
            .clone_git_source(
                repo.workdir().unwrap().to_str().unwrap(),
                &branch,
                &dest,
                "test",
                true,
            )
            .unwrap_err();

        let msg = err.to_string();
        assert!(
            msg.contains("git submodule update failed with exit code"),
            "unexpected error: {msg}"
        );
        assert!(
            msg.contains("fatal:"),
            "stderr tail should ride along in the error: {msg}"
        );
    }

    #[test]
    fn snapshot_handles_deeply_nested_long_paths() {
        let root = tempfile::tempdir().unwrap();
        let upstream = root.path().join("upstream");
        let mut repo = gix::init(&upstream).unwrap();
        {
            let mut config = repo.config_snapshot_mut();
            config
                .set_value(&gix::config::tree::User::NAME, "Wright Test")
                .unwrap();
            config
                .set_value(&gix::config::tree::User::EMAIL, "wright@example.invalid")
                .unwrap();
        }
        let blob_id = repo.write_blob(b"hello long path\n").unwrap().detach();
        let leaf_tree = gix::objs::Tree {
            entries: vec![gix::objs::tree::Entry {
                mode: gix::objs::tree::EntryKind::Blob.into(),
                filename: "deep_file.txt".into(),
                oid: blob_id,
            }],
        };
        let leaf_tree_id = repo.write_object(&leaf_tree).unwrap().detach();

        let long_dir_name = "this_is_a_very_long_directory_name_that_exceeds_ordinary_tar_header_limits_and_causes_issues";
        let sub_tree = gix::objs::Tree {
            entries: vec![gix::objs::tree::Entry {
                mode: gix::objs::tree::EntryKind::Tree.into(),
                filename: long_dir_name.into(),
                oid: leaf_tree_id,
            }],
        };
        let sub_tree_id = repo.write_object(&sub_tree).unwrap().detach();

        let root_tree = gix::objs::Tree {
            entries: vec![gix::objs::tree::Entry {
                mode: gix::objs::tree::EntryKind::Tree.into(),
                filename: "third-party/tbb/doc/main/reference/fg_resource_limiting".into(),
                oid: sub_tree_id,
            }],
        };
        let root_tree_id = repo.write_object(&root_tree).unwrap().detach();

        let _commit_id = repo
            .commit(
                "HEAD",
                "add deep tree",
                root_tree_id,
                Vec::<gix::ObjectId>::new(),
            )
            .unwrap();

        let snapshot_file = root.path().join("test_snapshot.tar.zst");
        write_tree_snapshot(&repo, root_tree_id, &snapshot_file).unwrap();

        let entries = read_snapshot(&snapshot_file);
        assert_eq!(entries.len(), 1);
        assert!(entries[0].0.contains("deep_file.txt"));
        assert_eq!(entries[0].1, "hello long path\n");
    }

    #[tokio::test]
    async fn test_private_repo_http_401_fails_with_clear_auth_error_immediately() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if let Ok(mut stream) = stream {
                    let mut buf = [0u8; 1024];
                    let _ = stream.read(&mut buf);
                    let resp = "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"Git\"\r\nContent-Length: 0\r\n\r\n";
                    let _ = stream.write_all(resp.as_bytes());
                }
            }
        });

        let root = tempfile::tempdir().unwrap();
        let sources_dir = root.path().join("sources");
        let dest = root.path().join("snapshot.tar.zst");
        let charge = test_charge(sources_dir);

        let url = format!("http://127.0.0.1:{port}/org/private-repo.git");
        let start = std::time::Instant::now();
        let result = charge.fetch_git_snapshot(&url, Some("main"), &dest, "test", false);
        let elapsed = start.elapsed();

        assert!(result.is_err(), "expected fetch to fail for 401");
        let err_msg = result.unwrap_err().to_string();
        assert!(
            err_msg.contains("authentication required or access denied"),
            "unexpected error message: {err_msg}"
        );
        assert!(
            err_msg.contains("private repository"),
            "expected hint about private repository: {err_msg}"
        );
        // Ensure it failed immediately and did not hang
        assert!(
            elapsed < std::time::Duration::from_secs(5),
            "fetch took too long ({:?}), possible hang",
            elapsed
        );
    }

    #[tokio::test]
    async fn test_private_repo_http_404_explains_private_repo_note() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if let Ok(mut stream) = stream {
                    let mut buf = [0u8; 1024];
                    let _ = stream.read(&mut buf);
                    let resp = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n";
                    let _ = stream.write_all(resp.as_bytes());
                }
            }
        });

        let root = tempfile::tempdir().unwrap();
        let sources_dir = root.path().join("sources");
        let dest = root.path().join("snapshot.tar.zst");
        let charge = test_charge(sources_dir);

        let url = format!("http://127.0.0.1:{port}/org/not-found-or-private.git");
        let result = charge.fetch_git_snapshot(&url, Some("main"), &dest, "test", false);

        assert!(result.is_err(), "expected fetch to fail for 404");
        let err_msg = result.unwrap_err().to_string();
        assert!(
            err_msg.contains("HTTP 404"),
            "expected HTTP 404 mention: {err_msg}"
        );
        assert!(
            err_msg.contains("private repository"),
            "expected hint about private repository: {err_msg}"
        );
    }

    #[tokio::test]
    async fn test_git_fetch_timeout() {
        use std::net::TcpListener;

        // Listener that accepts connections but never responds
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if let Ok(_stream) = stream {
                    // Hold the connection open without sending any data
                    std::thread::sleep(std::time::Duration::from_secs(2));
                }
            }
        });

        let root = tempfile::tempdir().unwrap();
        let sources_dir = root.path().join("sources");
        let dest = root.path().join("snapshot.tar.zst");

        let mut config = GlobalConfig::default();
        config.general.source_dir = sources_dir;
        config.network.download_timeout = 1; // 1 second timeout
        let pool = Arc::new(Semaphore::new(1));
        let charge = Charge::new(&config, pool);

        let url = format!("http://127.0.0.1:{port}/stalled-repo.git");
        let start = std::time::Instant::now();
        let result = charge.fetch_git_snapshot(&url, Some("main"), &dest, "test", false);
        let elapsed = start.elapsed();

        assert!(result.is_err(), "expected fetch to time out");
        let err_msg = result.unwrap_err().to_string();
        assert!(
            err_msg.contains("timed out"),
            "expected timeout error message, got: {err_msg}"
        );
        assert!(
            elapsed >= std::time::Duration::from_secs(1),
            "timeout occurred too quickly: {:?}",
            elapsed
        );
        assert!(
            elapsed < std::time::Duration::from_secs(5),
            "timeout took too long: {:?}",
            elapsed
        );
    }
}
