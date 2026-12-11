//! Config files declared in `[[output]].backup` must never be overwritten.
//!
//! These tests pin the backup-file contract across upgrades, forced redeploys,
//! and remove-then-install cycles: when a declared config file already exists
//! on disk, it stays intact and the incoming package default is written
//! alongside as `<path>.wnew`.

use std::path::{Path, PathBuf};

use wright::config::GlobalConfig;
use wright::database::{InstalledDb, SessionContext};
use wright::foundry::{BuildOptions, Foundry};
use wright::part::archive;
use wright::plan::manifest::PlanManifest;
use wright::transaction;

async fn build_part_archive(
    archive_dir: &Path,
    name: &str,
    version: &str,
    config_content: &str,
    bin_content: &str,
    declare_backup: bool,
) -> PathBuf {
    let plan_tmp = tempfile::tempdir().unwrap();
    let plan_dir = plan_tmp.path();

    let backup_line = if declare_backup {
        "backup = [\"/etc/app/config.toml\"]"
    } else {
        ""
    };

    let plan_toml = format!(
        r#"
name = "{name}"
version = "{version}"
release = 1
arch = "x86_64"
description = "backup config test part"
license = "MIT"

[[output]]
{backup_line}

[pipeline.staging]
isolation = "none"
script = """
install -dm755 ${{STAGING_DIR}}/etc/app
printf '%s' '{config_content}' > ${{STAGING_DIR}}/etc/app/config.toml
chmod 0640 ${{STAGING_DIR}}/etc/app/config.toml
install -dm755 ${{STAGING_DIR}}/usr/bin
printf '%s' '{bin_content}' > ${{STAGING_DIR}}/usr/bin/{name}
chmod 0755 ${{STAGING_DIR}}/usr/bin/{name}
"""
"#
    );

    std::fs::write(plan_dir.join("plan.toml"), plan_toml).unwrap();

    let manifest = PlanManifest::from_file(&plan_dir.join("plan.toml")).unwrap();
    let mut config = GlobalConfig::default();
    let build_tmp = tempfile::tempdir().unwrap();
    config.build.forge_dir = build_tmp.path().to_path_buf();

    let foundry = Foundry::new(config);
    let result = foundry
        .build(&manifest, plan_dir, Path::new("/"), BuildOptions::default())
        .await
        .unwrap();

    archive::create_part(&result.staging_dir, &manifest, archive_dir, None).unwrap()
}

fn session() -> SessionContext {
    SessionContext {
        id: "test".into(),
        command: "test".into(),
    }
}

#[tokio::test]
async fn test_upgrade_preserves_backup_config_and_writes_wnew() {
    let db = InstalledDb::open_in_memory().await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let ledger = tempfile::tempdir().unwrap();
    let archives = tempfile::tempdir().unwrap();

    let v1 = build_part_archive(
        archives.path(),
        "app",
        "1.0.0",
        "default-v1",
        "bin-v1",
        true,
    )
    .await;
    let v2 = build_part_archive(
        archives.path(),
        "app",
        "2.0.0",
        "default-v2",
        "bin-v2",
        true,
    )
    .await;

    transaction::deploy_part(&db, &v1, root.path(), false, session(), ledger.path())
        .await
        .unwrap();

    let config_path = root.path().join("etc/app/config.toml");
    let wnew_path = root.path().join("etc/app/config.toml.wnew");
    let bin_path = root.path().join("usr/bin/app");

    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), "default-v1");
    assert!(!wnew_path.exists());

    std::fs::write(&config_path, "user-custom-config").unwrap();

    transaction::upgrade_part(
        &db,
        &v2,
        root.path(),
        false,
        false,
        session(),
        ledger.path(),
    )
    .await
    .unwrap();

    assert_eq!(
        std::fs::read_to_string(&config_path).unwrap(),
        "user-custom-config",
        "upgrade must never overwrite a declared backup config file"
    );
    assert_eq!(
        std::fs::read_to_string(&wnew_path).unwrap(),
        "default-v2",
        "upgrade must write the new default config alongside as .wnew"
    );
    assert_eq!(
        std::fs::read_to_string(&bin_path).unwrap(),
        "bin-v2",
        "non-config files must still be updated during upgrade"
    );
}

#[tokio::test]
async fn test_upgrade_installs_backup_config_directly_when_missing() {
    let db = InstalledDb::open_in_memory().await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let ledger = tempfile::tempdir().unwrap();
    let archives = tempfile::tempdir().unwrap();

    let v1 = build_part_archive(
        archives.path(),
        "app",
        "1.0.0",
        "default-v1",
        "bin-v1",
        true,
    )
    .await;
    let v2 = build_part_archive(
        archives.path(),
        "app",
        "2.0.0",
        "default-v2",
        "bin-v2",
        true,
    )
    .await;

    transaction::deploy_part(&db, &v1, root.path(), false, session(), ledger.path())
        .await
        .unwrap();

    let config_path = root.path().join("etc/app/config.toml");
    let wnew_path = root.path().join("etc/app/config.toml.wnew");
    std::fs::remove_file(&config_path).unwrap();

    transaction::upgrade_part(
        &db,
        &v2,
        root.path(),
        false,
        false,
        session(),
        ledger.path(),
    )
    .await
    .unwrap();

    assert_eq!(
        std::fs::read_to_string(&config_path).unwrap(),
        "default-v2",
        "missing config file should be installed directly on upgrade"
    );
    assert!(
        !wnew_path.exists(),
        ".wnew must not be created when live config did not exist"
    );
}

#[tokio::test]
async fn test_upgrade_preserves_config_across_repeated_upgrades() {
    let db = InstalledDb::open_in_memory().await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let ledger = tempfile::tempdir().unwrap();
    let archives = tempfile::tempdir().unwrap();

    let v1 = build_part_archive(
        archives.path(),
        "app",
        "1.0.0",
        "default-v1",
        "bin-v1",
        true,
    )
    .await;
    let v2 = build_part_archive(
        archives.path(),
        "app",
        "2.0.0",
        "default-v2",
        "bin-v2",
        true,
    )
    .await;
    let v3 = build_part_archive(
        archives.path(),
        "app",
        "3.0.0",
        "default-v3",
        "bin-v3",
        true,
    )
    .await;

    transaction::deploy_part(&db, &v1, root.path(), false, session(), ledger.path())
        .await
        .unwrap();

    let config_path = root.path().join("etc/app/config.toml");
    let wnew_path = root.path().join("etc/app/config.toml.wnew");
    std::fs::write(&config_path, "user-custom-config").unwrap();

    transaction::upgrade_part(
        &db,
        &v2,
        root.path(),
        false,
        false,
        session(),
        ledger.path(),
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(&config_path).unwrap(),
        "user-custom-config"
    );
    assert_eq!(std::fs::read_to_string(&wnew_path).unwrap(), "default-v2");

    transaction::upgrade_part(
        &db,
        &v3,
        root.path(),
        false,
        false,
        session(),
        ledger.path(),
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(&config_path).unwrap(),
        "user-custom-config"
    );
    assert_eq!(std::fs::read_to_string(&wnew_path).unwrap(), "default-v3");
}

#[tokio::test]
async fn test_install_preserves_preexisting_backup_config_after_remove() {
    let db = InstalledDb::open_in_memory().await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let ledger = tempfile::tempdir().unwrap();
    let archives = tempfile::tempdir().unwrap();

    let v1 = build_part_archive(
        archives.path(),
        "app",
        "1.0.0",
        "default-v1",
        "bin-v1",
        true,
    )
    .await;
    let v2 = build_part_archive(
        archives.path(),
        "app",
        "2.0.0",
        "default-v2",
        "bin-v2",
        true,
    )
    .await;

    transaction::deploy_part(&db, &v1, root.path(), false, session(), ledger.path())
        .await
        .unwrap();

    let config_path = root.path().join("etc/app/config.toml");
    let wnew_path = root.path().join("etc/app/config.toml.wnew");
    std::fs::write(&config_path, "user-custom-config").unwrap();

    transaction::remove_part(&db, "app", root.path(), false, session())
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(&config_path).unwrap(),
        "user-custom-config"
    );

    transaction::deploy_part(&db, &v2, root.path(), false, session(), ledger.path())
        .await
        .unwrap();

    assert_eq!(
        std::fs::read_to_string(&config_path).unwrap(),
        "user-custom-config",
        "re-installing after removal must preserve the existing config file"
    );
    assert_eq!(
        std::fs::read_to_string(&wnew_path).unwrap(),
        "default-v2",
        "re-installing after removal must write the new default as .wnew"
    );
}

#[tokio::test]
async fn test_force_redeploy_preserves_backup_config() {
    let db = InstalledDb::open_in_memory().await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let ledger = tempfile::tempdir().unwrap();
    let archives = tempfile::tempdir().unwrap();

    let v1 = build_part_archive(
        archives.path(),
        "app",
        "1.0.0",
        "default-v1",
        "bin-v1",
        true,
    )
    .await;

    transaction::deploy_part(&db, &v1, root.path(), false, session(), ledger.path())
        .await
        .unwrap();

    let config_path = root.path().join("etc/app/config.toml");
    let wnew_path = root.path().join("etc/app/config.toml.wnew");
    std::fs::write(&config_path, "user-custom-config").unwrap();

    transaction::deploy_part(&db, &v1, root.path(), true, session(), ledger.path())
        .await
        .unwrap();

    assert_eq!(
        std::fs::read_to_string(&config_path).unwrap(),
        "user-custom-config"
    );
    assert_eq!(std::fs::read_to_string(&wnew_path).unwrap(), "default-v1");
}

#[tokio::test]
async fn test_upgrade_preserves_config_when_backup_added_in_new_version() {
    let db = InstalledDb::open_in_memory().await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let ledger = tempfile::tempdir().unwrap();
    let archives = tempfile::tempdir().unwrap();

    let v1 = build_part_archive(
        archives.path(),
        "app",
        "1.0.0",
        "default-v1",
        "bin-v1",
        false,
    )
    .await;
    let v2 = build_part_archive(
        archives.path(),
        "app",
        "2.0.0",
        "default-v2",
        "bin-v2",
        true,
    )
    .await;

    transaction::deploy_part(&db, &v1, root.path(), false, session(), ledger.path())
        .await
        .unwrap();

    let config_path = root.path().join("etc/app/config.toml");
    let wnew_path = root.path().join("etc/app/config.toml.wnew");
    std::fs::write(&config_path, "user-custom-config").unwrap();

    transaction::upgrade_part(
        &db,
        &v2,
        root.path(),
        false,
        false,
        session(),
        ledger.path(),
    )
    .await
    .unwrap();

    assert_eq!(
        std::fs::read_to_string(&config_path).unwrap(),
        "user-custom-config"
    );
    assert_eq!(std::fs::read_to_string(&wnew_path).unwrap(), "default-v2");
}

#[tokio::test]
async fn test_second_package_preserves_existing_backup_config_without_diversion() {
    let db = InstalledDb::open_in_memory().await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let ledger = tempfile::tempdir().unwrap();
    let archives = tempfile::tempdir().unwrap();

    let pkg_a = build_part_archive(
        archives.path(),
        "app-a",
        "1.0.0",
        "default-a",
        "bin-a",
        true,
    )
    .await;
    let pkg_b = build_part_archive(
        archives.path(),
        "app-b",
        "1.0.0",
        "default-b",
        "bin-b",
        true,
    )
    .await;

    transaction::deploy_part(&db, &pkg_a, root.path(), false, session(), ledger.path())
        .await
        .unwrap();

    let config_path = root.path().join("etc/app/config.toml");
    let wnew_path = root.path().join("etc/app/config.toml.wnew");
    let diverted_path = root.path().join("etc/app/config.toml.wright-diverted");
    std::fs::write(&config_path, "user-custom-config").unwrap();

    transaction::deploy_part(&db, &pkg_b, root.path(), false, session(), ledger.path())
        .await
        .unwrap();

    assert_eq!(
        std::fs::read_to_string(&config_path).unwrap(),
        "user-custom-config",
        "second package must preserve existing config file in place"
    );
    assert_eq!(
        std::fs::read_to_string(&wnew_path).unwrap(),
        "default-b",
        "second package must write its default as .wnew"
    );
    assert!(
        !diverted_path.exists(),
        "preserved backup config must not be diverted"
    );
}

#[tokio::test]
async fn test_upgrade_rollback_preserves_config_and_previous_wnew() {
    let db = InstalledDb::open_in_memory().await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let ledger = tempfile::tempdir().unwrap();
    let archives = tempfile::tempdir().unwrap();

    let build_two_config_archive = |version: &str, cfg: &str, zzz: &str, bin: &str| {
        let archive_dir = archives.path().to_path_buf();
        let version = version.to_string();
        let cfg = cfg.to_string();
        let zzz = zzz.to_string();
        let bin = bin.to_string();
        async move {
            let plan_tmp = tempfile::tempdir().unwrap();
            let plan_dir = plan_tmp.path();
            let plan_toml = format!(
                r#"
name = "app"
version = "{version}"
release = 1
arch = "x86_64"
description = "rollback config test part"
license = "MIT"

[[output]]
backup = ["/etc/app/config.toml", "/etc/app/zzz.conf"]

[pipeline.staging]
isolation = "none"
script = """
install -dm755 ${{STAGING_DIR}}/etc/app
printf '%s' '{cfg}' > ${{STAGING_DIR}}/etc/app/config.toml
printf '%s' '{zzz}' > ${{STAGING_DIR}}/etc/app/zzz.conf
install -dm755 ${{STAGING_DIR}}/usr/bin
printf '%s' '{bin}' > ${{STAGING_DIR}}/usr/bin/app
chmod 0755 ${{STAGING_DIR}}/usr/bin/app
"""
"#
            );
            std::fs::write(plan_dir.join("plan.toml"), plan_toml).unwrap();
            let manifest = PlanManifest::from_file(&plan_dir.join("plan.toml")).unwrap();
            let mut config = GlobalConfig::default();
            let build_tmp = tempfile::tempdir().unwrap();
            config.build.forge_dir = build_tmp.path().to_path_buf();
            let foundry = Foundry::new(config);
            let result = foundry
                .build(&manifest, plan_dir, Path::new("/"), BuildOptions::default())
                .await
                .unwrap();
            archive::create_part(&result.staging_dir, &manifest, &archive_dir, None).unwrap()
        }
    };

    let v1 = build_two_config_archive("1.0.0", "default-v1", "z-v1", "bin-v1").await;
    let v2 = build_two_config_archive("2.0.0", "default-v2", "z-v2", "bin-v2").await;
    let v3 = build_two_config_archive("3.0.0", "default-v3", "z-v3", "bin-v3").await;

    transaction::deploy_part(&db, &v1, root.path(), false, session(), ledger.path())
        .await
        .unwrap();

    let config_path = root.path().join("etc/app/config.toml");
    let wnew_path = root.path().join("etc/app/config.toml.wnew");
    let zzz_wnew_path = root.path().join("etc/app/zzz.conf.wnew");
    let bin_path = root.path().join("usr/bin/app");
    std::fs::write(&config_path, "user-custom-config").unwrap();

    transaction::upgrade_part(
        &db,
        &v2,
        root.path(),
        false,
        false,
        session(),
        ledger.path(),
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read_to_string(&wnew_path).unwrap(), "default-v2");
    assert_eq!(std::fs::read_to_string(&bin_path).unwrap(), "bin-v2");

    // Replace the second config's .wnew with a directory so writing it fails
    // mid-upgrade after config.toml.wnew has already been replaced.
    std::fs::remove_file(&zzz_wnew_path).unwrap();
    std::fs::create_dir(&zzz_wnew_path).unwrap();

    let err = transaction::upgrade_part(
        &db,
        &v3,
        root.path(),
        false,
        false,
        session(),
        ledger.path(),
    )
    .await;
    assert!(
        err.is_err(),
        "upgrade should fail when writing .wnew hits an existing directory"
    );

    assert_eq!(
        std::fs::read_to_string(&config_path).unwrap(),
        "user-custom-config",
        "rollback must keep the live config file intact"
    );
    assert_eq!(
        std::fs::read_to_string(&wnew_path).unwrap(),
        "default-v2",
        "rollback must restore the previous .wnew file"
    );
    assert_eq!(
        std::fs::read_to_string(&bin_path).unwrap(),
        "bin-v2",
        "rollback must restore the previous binary"
    );
}

#[tokio::test]
async fn test_reindex_preserves_backup_config_on_subsequent_remove() {
    let db = InstalledDb::open_in_memory().await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let ledger = tempfile::tempdir().unwrap();
    let parts_dir = tempfile::tempdir().unwrap();

    let v1 = build_part_archive(
        parts_dir.path(),
        "app",
        "1.0.0",
        "default-v1",
        "bin-v1",
        true,
    )
    .await;

    transaction::deploy_part(&db, &v1, root.path(), false, session(), ledger.path())
        .await
        .unwrap();

    let config_path = root.path().join("etc/app/config.toml");
    std::fs::write(&config_path, "user-custom-config").unwrap();

    // Rebuild the registry from parts_dir (as `wright doctor --reindex` does).
    let mut cfg = GlobalConfig::default();
    cfg.general.parts_dir = parts_dir.path().to_path_buf();
    wright::operations::db::execute_repair(&cfg, root.path(), Some(&db), false, false, false)
        .await
        .unwrap();

    let part = db.get_part("app").await.unwrap().unwrap();
    let files = db.get_files(part.id).await.unwrap();
    assert!(
        files
            .iter()
            .any(|f| f.path == "/etc/app/config.toml" && f.is_config),
        "reindexed registry must keep is_config = true from .PARTINFO"
    );

    transaction::remove_part(&db, "app", root.path(), false, session())
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(&config_path).unwrap(),
        "user-custom-config",
        "remove after reindex must still preserve declared backup config"
    );
}

#[tokio::test]
async fn test_regular_file_replacing_symlink_restores_symlink_on_rollback() {
    let db = InstalledDb::open_in_memory().await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let ledger = tempfile::tempdir().unwrap();
    let archives = tempfile::tempdir().unwrap();

    let plan_tmp = tempfile::tempdir().unwrap();
    let plan_dir = plan_tmp.path();
    let plan_toml = r#"
name = "symrollback"
version = "1.0.0"
release = 1
arch = "x86_64"
description = "symlink rollback test"
license = "MIT"

[[output]]
backup = ["/etc/app/zzz.conf"]

[pipeline.staging]
isolation = "none"
script = """
install -dm755 ${STAGING_DIR}/etc/app
printf '%s' 'new-regular' > ${STAGING_DIR}/etc/app/aaa
printf '%s' 'cfg' > ${STAGING_DIR}/etc/app/zzz.conf
"""
"#;
    std::fs::write(plan_dir.join("plan.toml"), plan_toml).unwrap();
    let manifest = PlanManifest::from_file(&plan_dir.join("plan.toml")).unwrap();
    let mut config = GlobalConfig::default();
    let build_tmp = tempfile::tempdir().unwrap();
    config.build.forge_dir = build_tmp.path().to_path_buf();
    let foundry = Foundry::new(config);
    let result = foundry
        .build(&manifest, plan_dir, Path::new("/"), BuildOptions::default())
        .await
        .unwrap();
    let archive_path =
        archive::create_part(&result.staging_dir, &manifest, archives.path(), None).unwrap();

    // Pre-populate: a symlink at /etc/app/aaa, a live backup config at /etc/app/zzz.conf,
    // and a directory at /etc/app/zzz.conf.wnew so installation fails right after /etc/app/aaa.
    let app_dir = root.path().join("etc/app");
    std::fs::create_dir_all(&app_dir).unwrap();
    let sym_path = app_dir.join("aaa");
    std::os::unix::fs::symlink("/original/symlink/target", &sym_path).unwrap();
    std::fs::write(app_dir.join("zzz.conf"), "live-config").unwrap();
    std::fs::create_dir(app_dir.join("zzz.conf.wnew")).unwrap();

    let err = transaction::deploy_part(
        &db,
        &archive_path,
        root.path(),
        false,
        session(),
        ledger.path(),
    )
    .await;
    assert!(
        err.is_err(),
        "deploy should fail when .wnew hits an existing directory"
    );

    let meta = std::fs::symlink_metadata(&sym_path).unwrap();
    assert!(
        meta.file_type().is_symlink(),
        "rollback must restore replaced symlink"
    );
    assert_eq!(
        std::fs::read_link(&sym_path).unwrap(),
        Path::new("/original/symlink/target")
    );
}
