//! Plan repository layout and tier policy through the CLI (ADR-0066).

use std::fs;
use std::path::Path;

use super::support::TestRoot;

fn write_plan(path: &Path, name: &str, extra: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        path,
        format!(
            "name = \"{name}\"\nversion = \"1.0.0\"\nrelease = 1\ndescription = \"repository fixture\"\nlicense = \"MIT\"\narch = \"x86_64\"\n{extra}"
        ),
    )
    .unwrap();
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn lint_enforces_sharded_layout_and_tier_policy() {
    let harness = TestRoot::new();
    let plans = harness.dir.path().join("plans");
    fs::write(
        plans.join("repo.toml"),
        "name = \"official\"\nlayout = \"sharded-v1\"\n\n[tiers]\ncore = [\"core\"]\ntesting = [\"core\", \"testing\"]\n",
    )
    .unwrap();
    write_plan(
        &plans.join("plans/ex/exp/plan.toml"),
        "exp",
        "tier = \"testing\"\n",
    );
    let base = plans.join("plans/ba/base/plan.toml");
    write_plan(&base, "base", "tier = \"core\"\nbuild_deps = [\"exp\"]\n");

    let failed = harness.run(&["lint"]);
    assert!(!failed.status.success(), "tier violation must fail lint");
    let report = stdout(&failed);
    assert!(
        report.contains("[L007] error") && report.contains("'exp' (tier 'testing')"),
        "{report}"
    );

    // Fixing the edge makes the repository clean; a sharded point lookup
    // still resolves the target.
    write_plan(&base, "base", "tier = \"core\"\n");
    harness.run_ok(&["lint"]);
    harness.run_ok(&["lint", "base"]);

    // A plan outside its shard is invisible by name and a lint error.
    write_plan(
        &plans.join("plans/net/curl/plan.toml"),
        "curl",
        "tier = \"core\"\n",
    );
    let misplaced = harness.run(&["lint", "base"]);
    assert!(!misplaced.status.success());
    let report = stdout(&misplaced);
    assert!(
        report.contains("[L006] error") && report.contains("plans/cu/curl/plan.toml"),
        "{report}"
    );
}

#[test]
fn duplicate_plan_names_in_one_root_are_rejected() {
    let harness = TestRoot::new();
    let plans = harness.dir.path().join("plans");
    write_plan(&plans.join("a/dup/plan.toml"), "dup", "");
    write_plan(&plans.join("b/dup/plan.toml"), "dup", "");

    let output = harness.run(&["lint", "dup"]);
    assert!(!output.status.success());
    let combined = format!(
        "{}{}",
        stdout(&output),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        combined.contains("duplicate plan name 'dup'")
            && combined.contains("a/dup/plan.toml")
            && combined.contains("b/dup/plan.toml"),
        "{combined}"
    );
}

#[test]
fn lint_checks_folios_in_the_plan_repository() {
    let harness = TestRoot::new();
    let plans = harness.dir.path().join("plans");
    write_plan(&plans.join("glibc/plan.toml"), "glibc", "");
    let folio = plans.join("folios/base.toml");
    fs::create_dir_all(folio.parent().unwrap()).unwrap();
    fs::write(
        &folio,
        "[folio]\nname = \"base\"\nversion = \"1\"\nplans = [\"glibc\", \"ghost\"]\n",
    )
    .unwrap();

    let failed = harness.run(&["lint"]);
    assert!(
        !failed.status.success(),
        "unknown folio plan must fail lint"
    );
    let report = stdout(&failed);
    assert!(
        report.contains("[L011] error") && report.contains("'@base' lists 'ghost'"),
        "{report}"
    );

    fs::write(
        &folio,
        "[folio]\nname = \"base\"\nversion = \"1\"\nplans = [\"glibc\"]\n",
    )
    .unwrap();
    harness.run_ok(&["lint"]);
}
