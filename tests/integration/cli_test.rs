//! CLI-level query and dry-run coverage through the real binary.
//!
//! The registry is seeded directly so these tests pin argument parsing,
//! target resolution, output shape, and exit codes without paying for a
//! build.

use std::process::Command;

use serde_json::Value;
use wright::database::InstalledDb;

use super::support::{Pty, TestRoot};

async fn seeded() -> TestRoot {
    let root = TestRoot::new();
    let plans: &[(&str, &[&str])] = &[
        ("networkmanager", &["libnm", "networkmanager"]),
        ("zlib", &["zlib"]),
    ];
    root.seed(plans).await;
    root
}

#[tokio::test]
async fn list_target_narrows_plan_and_output() {
    let root = seeded().await;

    let plan = root.run_ok(&["list", "networkmanager"]);
    assert_eq!(
        String::from_utf8_lossy(&plan.stdout).trim(),
        "networkmanager:libnm\nnetworkmanager:networkmanager"
    );

    let output = root.run_ok(&["list", "networkmanager:libnm"]);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "networkmanager:libnm"
    );
}

#[tokio::test]
async fn list_json_target_emits_canonical_records() {
    let root = seeded().await;
    let out = root.run_ok(&["list", "--json", "networkmanager:libnm"]);
    let value: Value = serde_json::from_slice(&out.stdout).expect("list --json is valid JSON");
    let records = value.as_array().expect("list --json is an array");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["target"], "networkmanager:libnm");
    assert_eq!(records[0]["name"], "libnm");
    assert_eq!(records[0]["plan_name"], "networkmanager");
}

#[tokio::test]
async fn info_files_plan_target_covers_every_output() {
    let root = seeded().await;

    let out = root.run_ok(&["info", "networkmanager", "--files"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("libnm: /usr/bin/libnm"),
        "missing libnm file: {stdout}"
    );
    assert!(
        stdout.contains("networkmanager: /usr/bin/networkmanager"),
        "missing networkmanager file: {stdout}"
    );

    let json = root.run_ok(&["info", "networkmanager", "--files", "--json"]);
    let value: Value =
        serde_json::from_slice(&json.stdout).expect("info --files --json is valid JSON");
    assert_eq!(value["plan"], "networkmanager");
    assert_eq!(value["outputs"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn info_files_single_output_keeps_the_flat_json_shape() {
    let root = seeded().await;
    let out = root.run_ok(&["info", "zlib", "--files", "--json"]);
    let value: Value =
        serde_json::from_slice(&out.stdout).expect("info --files --json is valid JSON");
    assert_eq!(value["part"], "zlib");
    assert_eq!(value["files"][0], "/usr/bin/zlib");
    assert!(
        value.get("outputs").is_none(),
        "single-output plan must keep the flat record: {value}"
    );
}

#[tokio::test]
async fn info_overview_and_path_owner_work() {
    let root = seeded().await;
    let overview = root.run_ok(&["info", "zlib", "--json"]);
    let value: Value = serde_json::from_slice(&overview.stdout).expect("info --json is valid JSON");
    assert_eq!(value["target"], "zlib");
    assert_eq!(value["installed"], true);
    assert_eq!(value["files"], 1);

    let owner = root.run_ok(&["info", "/usr/bin/zlib", "--json"]);
    let owned: Value =
        serde_json::from_slice(&owner.stdout).expect("info <path> --json is valid JSON");
    assert_eq!(owned[0]["owners"][0], "zlib");
}

#[tokio::test]
async fn doctor_reports_plan_scope_for_a_same_named_output() {
    let root = seeded().await;
    let out = root.run_ok(&["doctor", "--integrity-only", "--json", "networkmanager"]);
    let value: Value = serde_json::from_slice(&out.stdout).expect("doctor --json is valid JSON");
    assert_eq!(value["scope"], "networkmanager");
    assert_eq!(value["issue_count"], 0);
}

#[tokio::test]
async fn remove_dry_run_expands_a_plan_target() {
    let root = seeded().await;

    let plan = root.run_ok(&["remove", "--dry-run", "networkmanager"]);
    let stderr = String::from_utf8_lossy(&plan.stderr);
    assert!(
        stderr.contains("dry-run     remove 2 parts"),
        "plan target must expand: {stderr}"
    );
    assert!(stderr.contains("libnm"), "missing libnm: {stderr}");
    assert!(
        stderr.contains("networkmanager"),
        "missing networkmanager: {stderr}"
    );

    let output = root.run_ok(&["remove", "--dry-run", "networkmanager:libnm"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("dry-run     remove 1 part"),
        "output target must not expand: {stderr}"
    );
}

#[tokio::test]
async fn info_history_json_is_an_array_for_a_plan_target() {
    let root = seeded().await;
    let out = root.run_ok(&["info", "--history", "--json", "networkmanager"]);
    let value: Value =
        serde_json::from_slice(&out.stdout).expect("info --history --json is valid JSON");
    assert!(
        value.is_array(),
        "info --history --json must emit an array: {value}"
    );
}

#[tokio::test]
async fn remove_multi_part_prompt_cancels_on_no() {
    let root = seeded().await;
    let mut pty = Pty::open(80, 24);
    let mut command = Command::new(env!("CARGO_BIN_EXE_wright"));
    command
        .arg("--config")
        .arg(&root.config)
        .args(["remove", "networkmanager"])
        .stdin(pty.stdio())
        .stdout(pty.stdio())
        .stderr(pty.stdio());

    let mut child = command.spawn().expect("spawn wright in a pty");
    drop(command);
    pty.close_slave();
    pty.write(b"n\n");
    let raw = pty.read_all();
    assert_eq!(child.wait().expect("wait for wright").code(), Some(1));

    let text = String::from_utf8_lossy(&raw);
    assert!(
        text.contains("Remove 2 parts? [y/N]"),
        "confirmation prompt missing: {text}"
    );
    assert!(
        text.contains("Removal cancelled."),
        "cancel notice missing: {text}"
    );

    let db = InstalledDb::open(&root.db_path).await.unwrap();
    assert!(
        db.get_part("libnm").await.unwrap().is_some(),
        "declining must not remove libnm"
    );
    assert!(
        db.get_part("networkmanager").await.unwrap().is_some(),
        "declining must not remove networkmanager"
    );
}

#[tokio::test]
async fn info_plan_directory_is_not_misrouted_to_owner() {
    let root = seeded().await;
    let plan_dir = root.dir.path().join("local-sample");
    std::fs::create_dir_all(&plan_dir).unwrap();
    std::fs::write(
        plan_dir.join("plan.toml"),
        r#"
name = "local-sample"
version = "2.3.4"
release = 1
description = "Sample uninstalled multi-output plan"
license = "MIT"
arch = "x86_64"

[[output]]
name = "sample-bin"
description = "Sample binary output"
include = ["/usr/bin/**"]

[[output]]
name = "sample-lib"
description = "Sample library output"
include = ["/usr/lib/**"]
"#,
    )
    .unwrap();

    let out = root.run_ok(&["info", plan_dir.to_str().unwrap(), "--json"]);
    let value: Value = serde_json::from_slice(&out.stdout).expect("info <plan_dir> --json");
    assert_eq!(value["target"], "local-sample");
    assert_eq!(value["installed"], false);
    assert_eq!(value["version"], "2.3.4");
    assert_eq!(
        value["outputs"],
        serde_json::json!(["sample-bin", "sample-lib"])
    );
}

#[tokio::test]
async fn db_provide_snapshot_restore_and_clean_all_preview_work() {
    let root = seeded().await;

    root.run_ok(&["db", "provide", "host-libc", "2.41"]);
    let list = root.run_ok(&["list", "--filter", "provided"]);
    assert!(
        String::from_utf8_lossy(&list.stdout).contains("host-libc"),
        "provided part should appear in filtered list"
    );

    let backup = root.dir.path().join("manual.bak");
    let snap = root.run_ok(&["db", "snapshot", backup.to_str().unwrap(), "--json"]);
    let snap_json: Value = serde_json::from_slice(&snap.stdout).expect("db snapshot --json");
    assert_eq!(snap_json["output"], backup.to_str().unwrap());
    assert!(backup.is_file());

    // Delete the live database and verify `db restore` works cleanly without
    // crash_recover pre-creating/migrating a stub database.
    std::fs::remove_file(&root.db_path).unwrap();
    root.run_ok(&["db", "restore", backup.to_str().unwrap()]);
    let after = root.run_ok(&["list", "--filter", "provided"]);
    assert!(
        String::from_utf8_lossy(&after.stdout).contains("host-libc"),
        "restored DB must contain host-libc"
    );

    let clean = root.run_ok(&["clean", "--all", "-n"]);
    let stderr = String::from_utf8_lossy(&clean.stderr);
    assert!(
        stderr.contains("dry-run"),
        "clean --all -n should emit dry-run summary: {stderr}"
    );
}

#[tokio::test]
async fn doctor_verify_honors_json_and_root() {
    let root = seeded().await;
    let fake_root = root.dir.path().join("target-root");
    std::fs::create_dir_all(fake_root.join("usr/bin")).unwrap();
    std::fs::write(fake_root.join("usr/bin/zlib"), b"tampered").unwrap();

    // Seeded zlib has a recorded hash that differs from `tampered`, so
    // `doctor --verify` against `--root` detects the modification and emits JSON.
    let out = root.run(&[
        "doctor",
        "zlib",
        "--verify",
        "--json",
        "--db",
        root.db_path.to_str().unwrap(),
        "--root",
        fake_root.to_str().unwrap(),
    ]);
    assert!(!out.status.success(), "tampered file must fail verification");
    let value: Value = serde_json::from_slice(&out.stdout).expect("doctor --verify --json");
    assert_eq!(value["mode"], "verify");
    assert_eq!(value["scope"], "zlib");
    assert_eq!(value["checked"], 1);
    assert_eq!(value["issue_count"], 1);
    assert_eq!(value["failures"][0]["part"], "zlib");
}

#[tokio::test]
async fn launch_and_image_require_global_root() {
    let root = seeded().await;

    let launch_err = root.run(&["launch", "zlib"]);
    assert!(!launch_err.status.success());
    assert!(
        String::from_utf8_lossy(&launch_err.stderr).contains("--root <DIR>"),
        "launch without --root must explain requirement: {}",
        String::from_utf8_lossy(&launch_err.stderr)
    );

    let image_err = root.run(&["image", "--output", "/tmp/out.iso"]);
    assert!(!image_err.status.success());
    assert!(
        String::from_utf8_lossy(&image_err.stderr).contains("--root <DIR>"),
        "image without --root must explain requirement: {}",
        String::from_utf8_lossy(&image_err.stderr)
    );
}

#[tokio::test]
async fn install_deploys_archive_directly_and_via_no_build() {
    let root = seeded().await;
    let plan_dir = root.dir.path().join("plans/hello-arch");
    std::fs::create_dir_all(&plan_dir).unwrap();
    std::fs::write(
        plan_dir.join("plan.toml"),
        r#"
name = "hello-arch"
version = "1.0.0"
release = 1
description = "Archive deploy test"
license = "MIT"
arch = "x86_64"

[pipeline.staging]
isolation = "none"
script = """
install -dm755 "${STAGING_DIR}/usr/bin"
printf '#!/bin/sh\necho hi\n' > "${STAGING_DIR}/usr/bin/hello-arch"
chmod 755 "${STAGING_DIR}/usr/bin/hello-arch"
"""
"#,
    )
    .unwrap();

    // 1. Build and seal locally without deploying.
    let built = root.run_ok(&["build", "--seal", "hello-arch"]);
    let archive_path = String::from_utf8_lossy(&built.stdout)
        .lines()
        .find(|line| line.trim().ends_with(".wright.tar.zst"))
        .expect("build --seal must print archive path")
        .trim()
        .to_string();

    // 2. Deploy the archive directly via `wright install <archive>` into a fresh root.
    let target_root = root.dir.path().join("deploy-root");
    std::fs::create_dir_all(&target_root).unwrap();
    let root_arg = target_root.to_str().unwrap();
    root.run_ok(&["install", &archive_path, "--root", root_arg]);
    assert!(target_root.join("usr/bin/hello-arch").is_file());

    // History must record `install`, never the removed `merge` verb.
    let hist = root.run_ok(&["info", "hello-arch", "--history", "--json", "--root", root_arg]);
    let hist_json: Value = serde_json::from_slice(&hist.stdout).expect("history json");
    let command = hist_json[0]["command"].as_str().unwrap_or("");
    assert!(
        command.starts_with("install "),
        "archive deploy must record install in history, got: {command}"
    );

    // 3. Redeploy from parts_dir without building via `wright install --no-build --force`.
    root.run_ok(&[
        "install",
        "--no-build",
        "--force",
        "hello-arch",
        "--root",
        root_arg,
    ]);
    assert!(target_root.join("usr/bin/hello-arch").is_file());
}
