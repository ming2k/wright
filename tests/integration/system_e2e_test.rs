//! End-to-end install -> query -> remove in a disposable target root.
//!
//! This is the CLI system path without a host mutation: the plan tree, build
//! workspace, registry, and deployed files all live under a temporary root.

use std::fs;

use super::support::TestRoot;

const PLAN: &str = r#"
name = "hello-e2e"
version = "1.0.0"
release = 1
arch = "x86_64"
description = "system e2e fixture"
license = "MIT"

[pipeline.staging]
executor = "shell"
isolation = "none"
script = """
install -Dm755 /bin/true ${STAGING_DIR}/usr/bin/hello-e2e
"""
"#;

#[test]
fn install_query_remove_in_a_target_root() {
    let harness = TestRoot::new();
    let root = harness.root();
    // `install --root` reads plan sources from the host config but writes
    // artifacts, the registry, and deployed files into the target root.
    let plan_dir = harness.dir.path().join("plans/hello-e2e");
    fs::create_dir_all(&plan_dir).unwrap();
    fs::write(plan_dir.join("plan.toml"), PLAN).unwrap();
    let root_arg = root.to_str().expect("temporary root is UTF-8");

    let install = harness.run_ok(&["install", "hello-e2e", "--root", root_arg, "--yes"]);
    let install_log = String::from_utf8_lossy(&install.stderr);
    assert!(
        root.join("usr/bin/hello-e2e").exists(),
        "install did not deploy the file; log:\n{install_log}"
    );

    // A single output named after its plan is listed as the bare plan name.
    let list = harness.run_ok(&["list", "--root", root_arg]);
    let listed = String::from_utf8_lossy(&list.stdout);
    assert!(
        listed.lines().any(|line| line.trim() == "hello-e2e"),
        "list did not report the deployed target: {listed}"
    );

    let files = harness.run_ok(&["info", "--root", root_arg, "hello-e2e", "--files"]);
    assert!(
        String::from_utf8_lossy(&files.stdout).contains("/usr/bin/hello-e2e"),
        "files did not report the deployed path: {}",
        String::from_utf8_lossy(&files.stdout)
    );

    let remove = harness.run_ok(&["remove", "--root", root_arg, "--yes", "hello-e2e"]);
    let remove_log = String::from_utf8_lossy(&remove.stderr);
    assert!(
        !root.join("usr/bin/hello-e2e").exists(),
        "remove left the deployed file behind; log:\n{remove_log}"
    );

    let list = harness.run_ok(&["list", "--root", root_arg]);
    assert!(
        list.stdout.is_empty(),
        "registry still reports deployed parts: {}",
        String::from_utf8_lossy(&list.stdout)
    );
}
