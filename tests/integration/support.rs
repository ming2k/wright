//! Shared harness for CLI-level end-to-end tests.
//!
//! A test root owns a temporary config, plan/part/store/ledger directories,
//! and an installed-state database. Seeding writes registry rows directly so
//! query and dry-run commands can be exercised without building a plan.

#![allow(dead_code)]

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{FromRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use wright::database::{FileEntry, FileType, InstalledDb, NewPart, NewPlan};

/// A minimal PTY owned by the test. `posix_openpt` + `ptsname_r` avoids a
/// libutil link dependency and keeps the size ioctl authoritative.
pub struct Pty {
    master: File,
    slave: Option<RawFd>,
}

impl Pty {
    pub fn open(width: u16, height: u16) -> Self {
        // SAFETY: the PTY calls operate on fds created here; the winsize is a
        // plain C struct written only by the kernel-side ioctl.
        unsafe {
            let master = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY);
            assert!(
                master >= 0,
                "posix_openpt failed: {}",
                std::io::Error::last_os_error()
            );
            assert_eq!(libc::grantpt(master), 0, "grantpt failed");
            assert_eq!(libc::unlockpt(master), 0, "unlockpt failed");

            let mut name = [0 as libc::c_char; 128];
            assert_eq!(
                libc::ptsname_r(master, name.as_mut_ptr(), name.len()),
                0,
                "ptsname_r failed"
            );
            let slave = libc::open(name.as_ptr(), libc::O_RDWR | libc::O_NOCTTY);
            assert!(
                slave >= 0,
                "open slave failed: {}",
                std::io::Error::last_os_error()
            );

            let size = libc::winsize {
                ws_row: height,
                ws_col: width,
                ws_xpixel: 0,
                ws_ypixel: 0,
            };
            assert_eq!(
                libc::ioctl(slave, libc::TIOCSWINSZ, &size),
                0,
                "TIOCSWINSZ failed"
            );

            Self {
                master: File::from_raw_fd(master),
                slave: Some(slave),
            }
        }
    }

    pub fn stdio(&self) -> Stdio {
        let slave = self.slave.expect("slave still open");
        // SAFETY: dup returns a fresh owned fd for `Stdio` to close.
        unsafe {
            let fd = libc::dup(slave);
            assert!(fd >= 0, "dup failed: {}", std::io::Error::last_os_error());
            Stdio::from_raw_fd(fd)
        }
    }

    /// Close the parent's slave copy after spawn so the master sees EOF when
    /// the child exits.
    pub fn close_slave(&mut self) {
        if let Some(slave) = self.slave.take() {
            // SAFETY: `slave` is owned by this struct and closed once.
            unsafe { libc::close(slave) };
        }
    }

    pub fn write(&mut self, bytes: &[u8]) {
        self.master.write_all(bytes).expect("write pty");
        self.master.flush().expect("flush pty");
    }

    pub fn read_all(&mut self) -> Vec<u8> {
        let mut raw = Vec::new();
        let mut buffer = [0u8; 4096];
        loop {
            match self.master.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => raw.extend_from_slice(&buffer[..read]),
                Err(error) if error.raw_os_error() == Some(libc::EIO) => break,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => panic!("read pty: {error}"),
            }
        }
        raw
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.close_slave();
    }
}

pub struct TestRoot {
    pub dir: tempfile::TempDir,
    pub config: PathBuf,
    pub db_path: PathBuf,
    pub root: PathBuf,
}

impl TestRoot {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let plans_dir = base.join("plans");
        let folios_dir = base.join("folios");
        let parts_dir = base.join("parts");
        let store_dir = base.join("store");
        let source_dir = base.join("sources");
        let state_dir = base.join("state");
        let logs_dir = base.join("logs");
        let ledger_dir = base.join("ledger");
        let executors_dir = base.join("executors");
        let forge_dir = base.join("build");
        let root = base.join("root");
        let db_path = state_dir.join("wright.db");
        for dir in [
            &plans_dir,
            &folios_dir,
            &parts_dir,
            &store_dir,
            &source_dir,
            &state_dir,
            &logs_dir,
            &ledger_dir,
            &executors_dir,
            &forge_dir,
            &root,
        ] {
            std::fs::create_dir_all(dir).unwrap();
        }

        let config = base.join("wright.toml");
        std::fs::write(
            &config,
            format!(
                r#"[general]
arch = "x86_64"
plans_dir = "{}"
folios_dir = "{}"
parts_dir = "{}"
store_dir = "{}"
source_dir = "{}"
db_path = "{}"
logs_dir = "{}"
ledger_dir = "{}"
executors_dir = "{}"

[build]
forge_dir = "{}"
default_isolation = "none"
ccache = false

[network]
download_timeout = 300
retry_count = 3
"#,
                plans_dir.display(),
                folios_dir.display(),
                parts_dir.display(),
                store_dir.display(),
                source_dir.display(),
                db_path.display(),
                logs_dir.display(),
                ledger_dir.display(),
                executors_dir.display(),
                forge_dir.display(),
            ),
        )
        .unwrap();

        Self {
            dir,
            config,
            db_path,
            root,
        }
    }

    /// Seed one row per output with a synthetic file ownership record.
    pub async fn seed(&self, plans: &[(&str, &[&str])]) {
        let ledger = self.dir.path().join("ledger");
        let db = InstalledDb::open(&self.db_path, Some(&ledger))
            .await
            .unwrap();
        for &(plan, outputs) in plans {
            let plan_id = db
                .insert_plan(NewPlan {
                    name: plan,
                    version: "1.0.0",
                    release: 1,
                    arch: "x86_64",
                    ..Default::default()
                })
                .await
                .unwrap();
            for &output in outputs {
                let part_id = db
                    .insert_part(NewPart {
                        name: output,
                        plan_id,
                        ..Default::default()
                    })
                    .await
                    .unwrap();
                db.insert_files(
                    part_id,
                    &[FileEntry {
                        path: format!("/usr/bin/{output}"),
                        file_hash: Some("sha256:seed".to_string()),
                        file_type: FileType::File,
                        file_mode: Some(0o755),
                        file_size: Some(1),
                        is_config: false,
                    }],
                )
                .await
                .unwrap();
            }
        }
    }

    pub fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_wright"))
            .arg("--config")
            .arg(&self.config)
            .args(args)
            .output()
            .expect("spawn wright")
    }

    pub fn run_ok(&self, args: &[&str]) -> Output {
        let output = self.run(args);
        assert!(
            output.status.success(),
            "wright {args:?} failed with {:?}\nstdout:\n{}\nstderr:\n{}",
            output.status.code(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        output
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}
