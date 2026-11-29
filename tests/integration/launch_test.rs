use std::fs;
use std::path::PathBuf;
use std::process::Command;

use wright::config::GlobalConfig;
use wright::database::InstalledDb;
use wright::operations::launch::{self, LaunchRequest, LaunchSource};

// ── Fixtures ─────────────────────────────────────────────────────────

/// Minimal plan content for a shell-only plan (no compiler required).
fn simple_plan_toml(name: &str) -> String {
    format!(
        r#"
name = "{name}"
version = "1.0.0"
release = 1
description = "simple test plan"
license = "MIT"
arch = "x86_64"

[pipeline.staging]
executor = "shell"
isolation = "none"
script = "install -Dm644 /dev/null ${{STAGING_DIR}}/usr/share/{name}"
"#
    )
}

#[derive(Default)]
struct FolioOpts<'a> {
    assumes: &'a [(&'a str, &'a str)],
    hooks: &'a [&'a str],
}

fn folio_content(name: &str, version: &str, plans: &[&str], opts: &FolioOpts) -> String {
    let mut out = format!(
        r#"[folio]
name = "{name}"
version = "{version}"
description = "test folio"

plans = [{}]
"#,
        plans
            .iter()
            .map(|p| format!("\"{p}\""))
            .collect::<Vec<_>>()
            .join(", "),
    );

    for (an, av) in opts.assumes {
        out.push_str(&format!(
            "\n[[provide]]\nname = \"{an}\"\nversion = \"{av}\"\n"
        ));
    }
    for script in opts.hooks {
        out.push_str(&format!(
            "\n[[hook]]\nstage = \"post-launch\"\nscript = \"{script}\"\n"
        ));
    }
    out
}

fn write_plan(plans_dir: &std::path::Path, name: &str) {
    let dir = plans_dir.join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("plan.toml"), simple_plan_toml(name)).unwrap();
}

fn test_config(temp: &std::path::Path) -> GlobalConfig {
    let plans = temp.join("plans");
    let folios = plans.join("folios");
    let parts = temp.join("parts");
    let store = temp.join("store");
    let sources = temp.join("sources");
    let db_path = temp.join("wright.db");
    let logs = temp.join("logs");
    let forge = temp.join("forge");

    for d in [&plans, &folios, &parts, &store, &sources, &logs, &forge] {
        fs::create_dir_all(d).unwrap();
    }

    let mut config = GlobalConfig::default();
    config.general.plans_dir = plans;
    config.general.parts_dir = parts;
    config.general.store_dir = store;
    config.general.source_dir = sources;
    config.general.db_path = db_path;
    config.general.logs_dir = logs;
    config.build.forge_dir = forge;
    config.build.default_isolation = "none".to_string();
    config
}

fn folio_req(path: PathBuf, dry_run: bool, force: bool) -> LaunchRequest {
    LaunchRequest {
        source: LaunchSource::Folio(path),
        dry_run,
        force,
        fresh: false,
        no_cache: false,
        allow_directory: true,
        allow_nonempty: true,
        min_free_mib: 0,
        exact: false,
        prune: false,
    }
}

/// Folios directory of the test plan repository.
fn folios_of(config: &GlobalConfig) -> PathBuf {
    config.general.plans_dir.join("folios")
}

fn targets_req(
    plans_dir: Option<PathBuf>,
    targets: Vec<String>,
    dry_run: bool,
    force: bool,
) -> LaunchRequest {
    LaunchRequest {
        source: LaunchSource::Targets { plans_dir, targets },
        dry_run,
        force,
        fresh: false,
        no_cache: false,
        allow_directory: true,
        allow_nonempty: true,
        min_free_mib: 0,
        exact: false,
        prune: false,
    }
}

// ── Tests ────────────────────────────────────────────────────────────

#[tokio::test]
async fn refuses_root_slash() {
    let config = GlobalConfig::default();
    let db_path = PathBuf::from("/tmp/wright-launch-test-does-not-exist.db");
    let root_dir = PathBuf::from("/");

    let err = launch::execute_launch(
        targets_req(None, vec!["x".into()], false, false),
        &config,
        &db_path,
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap_err();
    assert!(format!("{err}").contains("refuses to fill `/`"), "{err}");
}

#[tokio::test]
async fn dry_run_has_no_side_effects() {
    let temp = tempfile::tempdir().unwrap();
    let config = test_config(temp.path());

    write_plan(&config.general.plans_dir, "simple-a");
    write_plan(&config.general.plans_dir, "simple-b");

    let folio_path = temp.path().join("test.toml");
    fs::write(
        &folio_path,
        folio_content(
            "test",
            "1",
            &["simple-a", "simple-b"],
            &FolioOpts::default(),
        ),
    )
    .unwrap();

    let root_dir = temp.path().join("target");
    let db_path = temp.path().join("target-db.db");

    launch::execute_launch(
        folio_req(folio_path, true, false),
        &config,
        &db_path,
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap();

    // Dry-run must not touch the target.
    assert!(
        !root_dir.exists(),
        "dry-run must not create the target root"
    );
    assert!(!db_path.exists(), "dry-run must not create the target db");
}

#[tokio::test]
async fn launches_folio() {
    let temp = tempfile::tempdir().unwrap();
    let config = test_config(temp.path());

    write_plan(&config.general.plans_dir, "simple-a");

    let folio_path = temp.path().join("test.toml");
    fs::write(
        &folio_path,
        folio_content("test", "1", &["simple-a"], &FolioOpts::default()),
    )
    .unwrap();

    let root_dir = temp.path().join("target");
    let db_path = temp.path().join("target-db.db");

    launch::execute_launch(
        folio_req(folio_path, false, false),
        &config,
        &db_path,
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap();

    assert!(root_dir.join("usr/share/simple-a").exists());
    assert!(
        root_dir
            .join("var/lib/wright/repo/plans/si/simple-a/plan.toml")
            .exists()
    );

    let cfg = fs::read_to_string(root_dir.join("etc/wright/wright.toml")).unwrap();
    assert!(cfg.contains("plans_dir     = \"/var/lib/wright/repo\""));
    assert!(cfg.contains("store_dir     = \"/var/lib/wright/store\""));
    assert!(cfg.contains("source_dir    = \"/var/lib/wright/sources\""));

    assert!(
        root_dir
            .join("var/lib/wright/repo/folios/test.toml")
            .exists()
    );
}

#[tokio::test]
async fn no_cache_launch_purges_only_the_target_root() {
    let temp = tempfile::tempdir().unwrap();
    let config = test_config(temp.path());

    write_plan(&config.general.plans_dir, "simple-nc");

    // Host caches must survive a target-root cold launch.
    let host_source = config.general.source_dir.join("host-source.bin");
    let host_store = config.general.store_dir.join("host.part");
    fs::write(&host_source, b"host").unwrap();
    fs::write(&host_store, b"host").unwrap();

    let root_dir = temp.path().join("target");
    let target_source = root_dir.join("var/lib/wright/sources/seed.bin");
    let target_store = root_dir.join("var/lib/wright/store/seed.part");
    let target_parts = root_dir.join("var/lib/wright/parts/keepme.txt");
    for path in [&target_source, &target_store, &target_parts] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"seed").unwrap();
    }

    launch::execute_launch(
        LaunchRequest {
            source: LaunchSource::Targets {
                plans_dir: None,
                targets: vec!["simple-nc".to_string()],
            },
            dry_run: false,
            force: false,
            fresh: false,
            no_cache: true,
            allow_directory: true,
            allow_nonempty: true,
            min_free_mib: 0,
            exact: false,
            prune: false,
        },
        &config,
        &temp.path().join("target-db.db"),
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap();

    assert!(root_dir.join("usr/share/simple-nc").exists());
    assert!(!target_source.exists(), "target source cache is purged");
    assert!(!target_store.exists(), "target CAS is purged");
    assert!(target_parts.exists(), "target parts inventory survives");
    assert!(host_source.exists(), "host source cache is untouched");
    assert!(host_store.exists(), "host CAS is untouched");
}

#[tokio::test]
async fn launches_plans_mode() {
    let temp = tempfile::tempdir().unwrap();
    let config = test_config(temp.path());

    write_plan(&config.general.plans_dir, "simple-c");

    let root_dir = temp.path().join("target");
    let db_path = temp.path().join("target-db.db");

    launch::execute_launch(
        targets_req(
            Some(config.general.plans_dir.clone()),
            vec!["simple-c".into()],
            false,
            false,
        ),
        &config,
        &db_path,
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap();

    assert!(root_dir.join("usr/share/simple-c").exists());
    assert!(
        root_dir
            .join("var/lib/wright/repo/plans/si/simple-c/plan.toml")
            .exists()
    );
}

#[tokio::test]
async fn resolves_folio_from_plan_repository() {
    // `@core` resolves from `<plans_dir>/folios/core.toml` (ADR-0067) and is
    // mirrored into the target repository.
    let temp = tempfile::tempdir().unwrap();
    let config = test_config(temp.path());

    write_plan(&config.general.plans_dir, "plan-x");
    fs::write(
        folios_of(&config).join("core.toml"),
        folio_content("core", "1", &["plan-x"], &FolioOpts::default()),
    )
    .unwrap();

    let root_dir = temp.path().join("target");
    let db_path = temp.path().join("target-db.db");

    launch::execute_launch(
        targets_req(None, vec!["@core".into()], false, false),
        &config,
        &db_path,
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap();

    assert!(root_dir.join("usr/share/plan-x").exists());
    assert!(
        root_dir
            .join("var/lib/wright/repo/folios/core.toml")
            .exists()
    );
}

#[tokio::test]
async fn plans_override_repository_takes_folio_precedence() {
    // `--plans <DIR>` names a repository searched first: its folio shadows
    // the configured repository's folio of the same name.
    let temp = tempfile::tempdir().unwrap();
    let config = test_config(temp.path());
    write_plan(&config.general.plans_dir, "plan-host");
    fs::write(
        folios_of(&config).join("core.toml"),
        folio_content("core", "1", &["plan-host"], &FolioOpts::default()),
    )
    .unwrap();

    let adhoc = temp.path().join("adhoc-repo");
    write_plan(&adhoc, "plan-y");
    fs::create_dir_all(adhoc.join("folios")).unwrap();
    fs::write(
        adhoc.join("folios/core.toml"),
        folio_content("core", "2", &["plan-y"], &FolioOpts::default()),
    )
    .unwrap();

    let root_dir = temp.path().join("target");
    let db_path = temp.path().join("target-db.db");

    launch::execute_launch(
        targets_req(Some(adhoc), vec!["@core".into()], false, false),
        &config,
        &db_path,
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap();

    assert!(root_dir.join("usr/share/plan-y").exists());
    assert!(!root_dir.join("usr/share/plan-host").exists());
    let mirrored =
        fs::read_to_string(root_dir.join("var/lib/wright/repo/folios/core.toml")).unwrap();
    assert!(mirrored.contains("plan-y"), "the winning folio is mirrored");
}

#[tokio::test]
async fn converges_on_rerun() {
    let temp = tempfile::tempdir().unwrap();
    let config = test_config(temp.path());

    write_plan(&config.general.plans_dir, "simple-d");

    let folio_path = temp.path().join("test.toml");
    fs::write(
        &folio_path,
        folio_content("test", "1", &["simple-d"], &FolioOpts::default()),
    )
    .unwrap();

    let root_dir = temp.path().join("target");
    let db_path = temp.path().join("target-db.db");

    launch::execute_launch(
        folio_req(folio_path.clone(), false, false),
        &config,
        &db_path,
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap();
    assert!(root_dir.join("usr/share/simple-d").exists());

    launch::execute_launch(
        folio_req(folio_path, false, false),
        &config,
        &db_path,
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap();
    assert!(root_dir.join("usr/share/simple-d").exists());
}

#[tokio::test]
async fn registers_provides() {
    let temp = tempfile::tempdir().unwrap();
    let config = test_config(temp.path());

    write_plan(&config.general.plans_dir, "simple-e");

    let folio_path = temp.path().join("test.toml");
    fs::write(
        &folio_path,
        folio_content(
            "test",
            "1",
            &["simple-e"],
            &FolioOpts {
                assumes: &[("linux", "6.12.0"), ("bash", "5.2")],
                ..Default::default()
            },
        ),
    )
    .unwrap();

    let root_dir = temp.path().join("target");
    let db_path = temp.path().join("target-db.db");

    launch::execute_launch(
        folio_req(folio_path, false, false),
        &config,
        &db_path,
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap();

    let db = InstalledDb::open(&db_path, None).await.unwrap();
    let linux = db.get_part("linux").await.unwrap().expect("linux part");
    assert_eq!(linux.origin, wright::database::Origin::External);
    assert_eq!(
        db.get_plan("linux").await.unwrap().unwrap().version,
        "6.12.0"
    );
    assert_eq!(db.get_plan("bash").await.unwrap().unwrap().version, "5.2");
}

#[tokio::test]
async fn runs_post_launch_hook() {
    let temp = tempfile::tempdir().unwrap();
    let config = test_config(temp.path());

    write_plan(&config.general.plans_dir, "simple-f");

    let folio_path = temp.path().join("test.toml");
    fs::write(
        &folio_path,
        folio_content(
            "test",
            "1",
            &["simple-f"],
            &FolioOpts {
                hooks: &["mkdir -p $ROOT/var/service && ln -s /etc/sv/sshd $ROOT/var/service/sshd"],
                ..Default::default()
            },
        ),
    )
    .unwrap();

    let root_dir = temp.path().join("target");
    let db_path = temp.path().join("target-db.db");

    launch::execute_launch(
        folio_req(folio_path, false, false),
        &config,
        &db_path,
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap();

    #[cfg(unix)]
    {
        let sshd = root_dir.join("var/service/sshd");
        assert!(std::fs::symlink_metadata(&sshd).is_ok());
        assert_eq!(
            std::fs::read_link(&sshd).unwrap().to_string_lossy(),
            "/etc/sv/sshd"
        );
    }
}

#[tokio::test]
async fn empty_targets_error() {
    let temp = tempfile::tempdir().unwrap();
    let config = GlobalConfig::default();
    let root_dir = temp.path().join("target");
    let db_path = temp.path().join("target-db.db");

    let err = launch::execute_launch(
        targets_req(None, vec![], false, false),
        &config,
        &db_path,
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap_err();
    assert!(format!("{err}").contains("nothing to do"), "{err}");
}

#[tokio::test]
async fn launches_multiple_plans() {
    let temp = tempfile::tempdir().unwrap();
    let config = test_config(temp.path());

    write_plan(&config.general.plans_dir, "p1");
    write_plan(&config.general.plans_dir, "p2");
    write_plan(&config.general.plans_dir, "p3");

    let folio_path = temp.path().join("test.toml");
    fs::write(
        &folio_path,
        folio_content("test", "1", &["p1", "p2", "p3"], &FolioOpts::default()),
    )
    .unwrap();

    let root_dir = temp.path().join("target");
    let db_path = temp.path().join("target-db.db");

    launch::execute_launch(
        folio_req(folio_path, false, false),
        &config,
        &db_path,
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap();

    for p in ["p1", "p2", "p3"] {
        assert!(root_dir.join(format!("usr/share/{p}")).exists());
    }
}

#[tokio::test]
async fn creates_target_skeleton() {
    let temp = tempfile::tempdir().unwrap();
    let config = test_config(temp.path());

    write_plan(&config.general.plans_dir, "simple-g");

    let folio_path = temp.path().join("test.toml");
    fs::write(
        &folio_path,
        folio_content("test", "1", &["simple-g"], &FolioOpts::default()),
    )
    .unwrap();

    let root_dir = temp.path().join("target");
    let db_path = temp.path().join("target-db.db");

    launch::execute_launch(
        folio_req(folio_path, false, false),
        &config,
        &db_path,
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap();

    for dir in [
        "var/lib/wright",
        "var/lib/wright/parts",
        "var/lib/wright/store",
        "var/lib/wright/staging",
        "var/lib/wright/locks",
        "var/lib/wright/repo",
        "var/lib/wright/sources",
        "var/log/wright",
        "var/tmp/wright",
        "etc/wright",
    ] {
        assert!(root_dir.join(dir).exists(), "missing skeleton dir: {dir}");
    }
}

#[tokio::test]
async fn concurrent_targets_dont_interfere() {
    let temp_a = tempfile::tempdir().unwrap();
    let temp_b = tempfile::tempdir().unwrap();

    let config_a = test_config(temp_a.path());
    let config_b = test_config(temp_b.path());

    write_plan(&config_a.general.plans_dir, "concurrent-a");
    write_plan(&config_b.general.plans_dir, "concurrent-b");

    let folio_a = temp_a.path().join("folio-a.toml");
    let folio_b = temp_b.path().join("folio-b.toml");
    fs::write(
        &folio_a,
        folio_content("fa", "1", &["concurrent-a"], &FolioOpts::default()),
    )
    .unwrap();
    fs::write(
        &folio_b,
        folio_content("fb", "1", &["concurrent-b"], &FolioOpts::default()),
    )
    .unwrap();

    let root_a = temp_a.path().join("target");
    let root_b = temp_b.path().join("target");
    let db_a = temp_a.path().join("target.db");
    let db_b = temp_b.path().join("target.db");

    let (res_a, res_b) = tokio::join!(
        launch::execute_launch(
            folio_req(folio_a, false, false),
            &config_a,
            &db_a,
            &root_a,
            0,
            false
        ),
        launch::execute_launch(
            folio_req(folio_b, false, false),
            &config_b,
            &db_b,
            &root_b,
            0,
            false
        ),
    );
    res_a.unwrap();
    res_b.unwrap();

    assert!(root_a.join("usr/share/concurrent-a").exists());
    assert!(root_b.join("usr/share/concurrent-b").exists());
    assert!(!root_a.join("usr/share/concurrent-b").exists());
    assert!(!root_b.join("usr/share/concurrent-a").exists());
}

#[tokio::test]
async fn incremental_convergence() {
    let temp = tempfile::tempdir().unwrap();
    let config = test_config(temp.path());

    write_plan(&config.general.plans_dir, "incr-a");
    write_plan(&config.general.plans_dir, "incr-b");

    let folio_path = temp.path().join("folio.toml");
    fs::write(
        &folio_path,
        folio_content("incr", "1", &["incr-a"], &FolioOpts::default()),
    )
    .unwrap();

    let root_dir = temp.path().join("target");
    let db_path = temp.path().join("target.db");

    launch::execute_launch(
        folio_req(folio_path.clone(), false, false),
        &config,
        &db_path,
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap();
    assert!(root_dir.join("usr/share/incr-a").exists());
    assert!(!root_dir.join("usr/share/incr-b").exists());

    fs::write(
        &folio_path,
        folio_content("incr", "1", &["incr-a", "incr-b"], &FolioOpts::default()),
    )
    .unwrap();

    launch::execute_launch(
        folio_req(folio_path, false, false),
        &config,
        &db_path,
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap();

    assert!(root_dir.join("usr/share/incr-a").exists());
    assert!(root_dir.join("usr/share/incr-b").exists());
}

#[tokio::test]
async fn target_wright_toml_loads_clean() {
    let temp = tempfile::tempdir().unwrap();
    let config = test_config(temp.path());

    write_plan(&config.general.plans_dir, "cfg-plan");

    let folio_path = temp.path().join("folio.toml");
    fs::write(
        &folio_path,
        folio_content("cfg", "1", &["cfg-plan"], &FolioOpts::default()),
    )
    .unwrap();

    let root_dir = temp.path().join("target");
    let db_path = root_dir.join("var/lib/wright/wright.db");

    launch::execute_launch(
        folio_req(folio_path, false, false),
        &config,
        &db_path,
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap();

    let target_config = root_dir.join("etc/wright/wright.toml");
    let loaded = GlobalConfig::load(Some(&target_config)).unwrap();
    assert_eq!(
        loaded.general.plans_dir,
        PathBuf::from("/var/lib/wright/repo")
    );
    assert_eq!(
        loaded.general.parts_dir,
        PathBuf::from("/var/lib/wright/parts")
    );
    assert_eq!(
        loaded.general.store_dir,
        PathBuf::from("/var/lib/wright/store")
    );
    assert_eq!(
        loaded.general.source_dir,
        PathBuf::from("/var/lib/wright/sources")
    );
    assert_eq!(
        loaded.general.db_path,
        PathBuf::from("/var/lib/wright/wright.db")
    );
    assert_eq!(
        loaded.general.ledger_dir,
        PathBuf::from("/var/lib/wright/ledger")
    );
    assert_eq!(
        loaded.build.forge_dir,
        PathBuf::from("/var/tmp/wright/workshop")
    );
}

#[tokio::test]
async fn force_rebuild_succeeds() {
    let temp = tempfile::tempdir().unwrap();
    let config = test_config(temp.path());

    write_plan(&config.general.plans_dir, "force-plan");

    let folio_path = temp.path().join("folio.toml");
    fs::write(
        &folio_path,
        folio_content("force", "1", &["force-plan"], &FolioOpts::default()),
    )
    .unwrap();

    let root_dir = temp.path().join("target");
    let db_path = temp.path().join("target.db");

    launch::execute_launch(
        folio_req(folio_path.clone(), false, false),
        &config,
        &db_path,
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap();
    assert!(root_dir.join("usr/share/force-plan").exists());

    launch::execute_launch(
        folio_req(folio_path, false, true),
        &config,
        &db_path,
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap();
    assert!(root_dir.join("usr/share/force-plan").exists());
}

#[tokio::test]
async fn host_database_state_does_not_leak_into_launch_resolution() {
    let temp = tempfile::tempdir().unwrap();
    let config = test_config(temp.path());
    write_plan(&config.general.plans_dir, "host-provided");

    // Simulate the trap: the host already satisfies the plan name. A target
    // launch must ignore that state and install into the empty target.
    let host_db = InstalledDb::open(&config.general.db_path, None)
        .await
        .unwrap();
    host_db
        .provide_part("host-provided", "1.0.0")
        .await
        .unwrap();
    drop(host_db);

    let folio_path = temp.path().join("host-db.toml");
    fs::write(
        &folio_path,
        folio_content("host-db", "1", &["host-provided"], &FolioOpts::default()),
    )
    .unwrap();

    let root_dir = temp.path().join("target");
    let target_db = temp.path().join("target-db.db");
    launch::execute_launch(
        folio_req(folio_path, false, false),
        &config,
        &target_db,
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap();

    assert!(
        root_dir.join("usr/share/host-provided").exists(),
        "target install must not be skipped because the host DB knows the name"
    );
}

#[test]
fn dry_run_through_cli_does_not_create_target_or_host_database() {
    let temp = tempfile::tempdir().unwrap();
    let plans = temp.path().join("plans");
    write_plan(&plans, "dry-plan");

    let parts = temp.path().join("parts");
    let store = temp.path().join("store");
    let sources = temp.path().join("sources");
    let logs = temp.path().join("logs");
    let forge = temp.path().join("forge");
    let executors = temp.path().join("executors");
    for dir in [&parts, &store, &sources, &logs, &forge, &executors] {
        fs::create_dir_all(dir).unwrap();
    }
    let host_db = temp.path().join("host.db");
    let config_path = temp.path().join("wright.toml");
    fs::write(
        &config_path,
        format!(
            r#"[general]
arch = "x86_64"
plans_dir = "{}"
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
"#,
            plans.display(),
            parts.display(),
            store.display(),
            sources.display(),
            host_db.display(),
            logs.display(),
            temp.path().join("ledger").display(),
            executors.display(),
            forge.display(),
        ),
    )
    .unwrap();

    let root = temp.path().join("target");
    let output = Command::new(env!("CARGO_BIN_EXE_wright"))
        .arg("--config")
        .arg(&config_path)
        .args(["launch", "--root"])
        .arg(&root)
        .args(["--plans"])
        .arg(&plans)
        .args(["--dry-run", "dry-plan"])
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "dry-run failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!root.exists(), "dry-run must not create the target root");
    assert!(
        !host_db.exists(),
        "dry-run must not create the host database"
    );
}

#[tokio::test]
async fn post_launch_hooks_are_once_and_force_reruns_them() {
    let temp = tempfile::tempdir().unwrap();
    let config = test_config(temp.path());
    write_plan(&config.general.plans_dir, "hook-plan");

    let folio_path = temp.path().join("hook.toml");
    fs::write(
        &folio_path,
        folio_content(
            "hook",
            "1",
            &["hook-plan"],
            &FolioOpts {
                hooks: &["echo run >> $ROOT/hook.log"],
                ..Default::default()
            },
        ),
    )
    .unwrap();

    let root_dir = temp.path().join("target");
    let db_path = temp.path().join("target-db.db");
    for force in [false, false, true] {
        launch::execute_launch(
            folio_req(folio_path.clone(), false, force),
            &config,
            &db_path,
            &root_dir,
            0,
            false,
        )
        .await
        .unwrap();
    }

    let lines = fs::read_to_string(root_dir.join("hook.log")).unwrap();
    assert_eq!(
        lines.lines().count(),
        2,
        "the hook runs once, is skipped on convergence, and runs again under --force"
    );
}

#[tokio::test]
async fn boot_contract_is_written_and_enforced() {
    let temp = tempfile::tempdir().unwrap();
    let config = test_config(temp.path());
    write_plan(&config.general.plans_dir, "boot-plan");

    let root_dir = temp.path().join("target");
    let db_path = temp.path().join("target-db.db");

    let missing = temp.path().join("missing-boot.toml");
    fs::write(
        &missing,
        r#"[folio]
name = "missing"
version = "1"
plans = ["boot-plan"]

[boot]
kernel = "/boot/vmlinuz"
"#,
    )
    .unwrap();
    let error = launch::execute_launch(
        folio_req(missing, false, false),
        &config,
        &db_path,
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap_err();
    assert!(
        format!("{error}").contains("boot contract is not satisfied"),
        "{error}"
    );

    let good = temp.path().join("good-boot.toml");
    fs::write(
        &good,
        r#"[folio]
name = "good"
version = "1"
plans = ["boot-plan"]

[boot]
kernel = "/boot/vmlinuz"
required_paths = ["/etc/fstab"]

[[hook]]
stage = "post-launch"
script = "mkdir -p $ROOT/boot && printf kernel > $ROOT/boot/vmlinuz && printf fstab > $ROOT/etc/fstab"
"#,
    )
    .unwrap();
    launch::execute_launch(
        folio_req(good, false, false),
        &config,
        &db_path,
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap();
    assert!(root_dir.join("etc/wright/boot.toml").is_file());
    let system_manifest = wright::part::system::SystemManifest::load(&root_dir)
        .unwrap()
        .unwrap();
    assert_eq!(system_manifest.name, "good");
    assert_eq!(system_manifest.plans[0].name, "boot-plan");

    let target_config = config.rooted_for_target(&root_dir);
    let db = wright::database::ReadOnlyDb::open_read_only(&db_path)
        .await
        .unwrap();
    wright::operations::doctor::execute_doctor(&db, &root_dir, &target_config)
        .await
        .unwrap();
}

#[tokio::test]
async fn non_mountpoint_target_requires_allow_directory() {
    let temp = tempfile::tempdir().unwrap();
    let config = test_config(temp.path());
    write_plan(&config.general.plans_dir, "safety-plan");
    let folio_path = temp.path().join("safety.toml");
    fs::write(
        &folio_path,
        folio_content("safety", "1", &["safety-plan"], &FolioOpts::default()),
    )
    .unwrap();

    let root_dir = temp.path().join("target");
    fs::create_dir_all(&root_dir).unwrap();
    let db_path = temp.path().join("target-db.db");
    let mut request = folio_req(folio_path, false, false);
    request.allow_directory = false;
    request.min_free_mib = 0;
    let error = launch::execute_launch(request, &config, &db_path, &root_dir, 0, false)
        .await
        .unwrap_err();
    assert!(format!("{error}").contains("not a mount point"), "{error}");
}

#[tokio::test]
async fn resolution_does_not_create_a_missing_database() {
    let temp = tempfile::tempdir().unwrap();
    let config = test_config(temp.path());
    write_plan(&config.general.plans_dir, "resolve-only");
    assert!(!config.general.db_path.exists());

    let resolved = wright::resolve::resolve_build_set(
        &config,
        &config.general.db_path,
        vec!["resolve-only".to_string()],
        wright::resolve::ResolveOptions {
            match_policies: vec![wright::resolve::MatchPolicy::Outdated],
            include_targets: true,
            preserve_targets: false,
            ..Default::default()
        },
    )
    .await
    .unwrap();

    assert_eq!(resolved.names, vec!["resolve-only".to_string()]);
    assert!(
        !config.general.db_path.exists(),
        "resolution is read-only and must not create the registry"
    );
}

#[tokio::test]
async fn exact_and_prune_make_the_folio_closed_world() {
    let temp = tempfile::tempdir().unwrap();
    let config = test_config(temp.path());
    write_plan(&config.general.plans_dir, "keep-a");
    write_plan(&config.general.plans_dir, "keep-b");

    let root_dir = temp.path().join("target");
    let db_path = temp.path().join("target-db.db");

    let first = temp.path().join("first.toml");
    fs::write(
        &first,
        folio_content(
            "first",
            "1",
            &["keep-a"],
            &FolioOpts {
                assumes: &[("stale-provide", "1")],
                ..Default::default()
            },
        ),
    )
    .unwrap();
    launch::execute_launch(
        folio_req(first, false, false),
        &config,
        &db_path,
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap();

    let second = temp.path().join("second.toml");
    fs::write(
        &second,
        folio_content("second", "1", &["keep-b"], &FolioOpts::default()),
    )
    .unwrap();

    let mut exact = folio_req(second.clone(), false, false);
    exact.exact = true;
    let error = launch::execute_launch(exact, &config, &db_path, &root_dir, 0, false)
        .await
        .unwrap_err();
    assert!(
        format!("{error}").contains("outside the folio closure"),
        "{error}"
    );

    let mut prune = folio_req(second, false, false);
    prune.prune = true;
    launch::execute_launch(prune, &config, &db_path, &root_dir, 0, false)
        .await
        .unwrap();
    assert!(!root_dir.join("usr/share/keep-a").exists());
    assert!(root_dir.join("usr/share/keep-b").exists());
    let db = InstalledDb::open(&db_path, None).await.unwrap();
    assert!(
        db.get_part("stale-provide").await.unwrap().is_none(),
        "prune must also remove stale external provides"
    );
}

#[tokio::test]
async fn foreign_nonempty_target_requires_allow_nonempty() {
    let temp = tempfile::tempdir().unwrap();
    let config = test_config(temp.path());
    write_plan(&config.general.plans_dir, "nonempty-plan");
    let folio_path = temp.path().join("nonempty.toml");
    fs::write(
        &folio_path,
        folio_content("nonempty", "1", &["nonempty-plan"], &FolioOpts::default()),
    )
    .unwrap();

    let root_dir = temp.path().join("target");
    fs::create_dir_all(&root_dir).unwrap();
    fs::write(root_dir.join("keep.txt"), b"user data").unwrap();
    let mut request = folio_req(folio_path, false, false);
    request.allow_nonempty = false;
    request.min_free_mib = 0;
    let error = launch::execute_launch(
        request,
        &config,
        &temp.path().join("target-db.db"),
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap_err();
    assert!(format!("{error}").contains("not empty"), "{error}");
    assert_eq!(fs::read(root_dir.join("keep.txt")).unwrap(), b"user data");
}

#[test]
fn cli_rejects_an_unmounted_target_without_creating_state() {
    let test = super::support::TestRoot::new();
    write_plan(&test.dir.path().join("plans"), "unmounted-plan");
    let target = test.dir.path().join("fresh-target");

    let output = Command::new(env!("CARGO_BIN_EXE_wright"))
        .arg("--config")
        .arg(&test.config)
        .args(["launch", "--root"])
        .arg(&target)
        .arg("--plans")
        .arg(test.dir.path().join("plans"))
        .arg("unmounted-plan")
        .output()
        .unwrap();

    assert!(!output.status.success());
    assert!(
        !target.exists(),
        "an invalid target must not be created before validation"
    );
    assert!(!test.db_path.exists(), "host registry must not be touched");
}

#[test]
fn remove_dry_run_does_not_create_a_missing_registry() {
    let test = super::support::TestRoot::new();
    let target = test.dir.path().join("target-root");
    let output = Command::new(env!("CARGO_BIN_EXE_wright"))
        .arg("--config")
        .arg(&test.config)
        .args(["remove", "--root"])
        .arg(&target)
        .args(["--dry-run", "missing"])
        .output()
        .unwrap();

    assert!(!output.status.success());
    assert!(!target.exists(), "dry-run must not create the target root");
    assert!(
        !target.join("var/lib/wright/wright.db").exists(),
        "dry-run must not create the target registry"
    );
}

#[tokio::test]
async fn target_plan_and_folio_mirror_prunes_stale_sources() {
    let temp = tempfile::tempdir().unwrap();
    let config = test_config(temp.path());
    write_plan(&config.general.plans_dir, "mirror-a");
    write_plan(&config.general.plans_dir, "mirror-b");

    let root_dir = temp.path().join("target");
    let db_path = temp.path().join("target-db.db");
    let first = temp.path().join("first.toml");
    fs::write(
        &first,
        folio_content("first", "1", &["mirror-a"], &FolioOpts::default()),
    )
    .unwrap();
    launch::execute_launch(
        folio_req(first, false, false),
        &config,
        &db_path,
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap();
    assert!(
        root_dir
            .join("var/lib/wright/repo/folios/first.toml")
            .exists()
    );

    // Remove mirror-a's source and launch a second folio. The target mirror
    // must drop the stale plan source and stale folio file.
    fs::remove_dir_all(config.general.plans_dir.join("mirror-a")).unwrap();
    let second = temp.path().join("second.toml");
    fs::write(
        &second,
        folio_content("second", "1", &["mirror-b"], &FolioOpts::default()),
    )
    .unwrap();
    launch::execute_launch(
        folio_req(second, false, false),
        &config,
        &db_path,
        &root_dir,
        0,
        false,
    )
    .await
    .unwrap();

    assert!(
        !root_dir
            .join("var/lib/wright/repo/plans/mi/mirror-a")
            .exists()
    );
    assert!(
        root_dir
            .join("var/lib/wright/repo/plans/mi/mirror-b")
            .exists()
    );
    assert!(
        !root_dir
            .join("var/lib/wright/repo/folios/first.toml")
            .exists()
    );
    assert!(
        root_dir
            .join("var/lib/wright/repo/folios/second.toml")
            .exists()
    );
}
