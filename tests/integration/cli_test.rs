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
async fn files_plan_target_covers_every_output() {
    let root = seeded().await;

    let out = root.run_ok(&["files", "networkmanager"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("libnm: /usr/bin/libnm"),
        "missing libnm file: {stdout}"
    );
    assert!(
        stdout.contains("networkmanager: /usr/bin/networkmanager"),
        "missing networkmanager file: {stdout}"
    );

    let json = root.run_ok(&["files", "--json", "networkmanager"]);
    let value: Value = serde_json::from_slice(&json.stdout).expect("files --json is valid JSON");
    assert_eq!(value["plan"], "networkmanager");
    assert_eq!(value["outputs"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn files_single_output_keeps_the_flat_json_shape() {
    let root = seeded().await;
    let out = root.run_ok(&["files", "--json", "zlib"]);
    let value: Value = serde_json::from_slice(&out.stdout).expect("files --json is valid JSON");
    assert_eq!(value["part"], "zlib");
    assert_eq!(value["files"][0], "/usr/bin/zlib");
    assert!(
        value.get("outputs").is_none(),
        "single-output plan must keep the flat record: {value}"
    );
}

#[tokio::test]
async fn check_reports_plan_scope_for_a_same_named_output() {
    let root = seeded().await;
    let out = root.run_ok(&["check", "--integrity-only", "--json", "networkmanager"]);
    let value: Value = serde_json::from_slice(&out.stdout).expect("check --json is valid JSON");
    assert_eq!(value["scope"], "networkmanager");
    assert_eq!(value["issue_count"], 0);
}

#[tokio::test]
async fn remove_dry_run_expands_a_plan_target() {
    let root = seeded().await;

    let plan = root.run_ok(&["remove", "--dry-run", "networkmanager"]);
    let stderr = String::from_utf8_lossy(&plan.stderr);
    assert!(
        stderr.contains("would remove 2 part(s)"),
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
        stderr.contains("would remove 1 part(s)"),
        "output target must not expand: {stderr}"
    );
}

#[tokio::test]
async fn history_json_is_an_array_for_a_plan_target() {
    let root = seeded().await;
    let out = root.run_ok(&["history", "--json", "networkmanager"]);
    let value: Value = serde_json::from_slice(&out.stdout).expect("history --json is valid JSON");
    assert!(
        value.is_array(),
        "history --json must emit an array: {value}"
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

    let db = InstalledDb::open(&root.db_path, Some(&root.dir.path().join("ledger")))
        .await
        .unwrap();
    assert!(
        db.get_part("libnm").await.unwrap().is_some(),
        "declining must not remove libnm"
    );
    assert!(
        db.get_part("networkmanager").await.unwrap().is_some(),
        "declining must not remove networkmanager"
    );
}
