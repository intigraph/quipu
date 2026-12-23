//! Isolate HOME in child processes so other tests never see a modified environment.
use quipu::QuipuConfig;
use std::{fs, path::Path, process::Command};

#[test]
fn read_settings() {
    let Ok(expected) = std::env::var("QUIPU_TEST_EXPECTED_FILE") else {
        return;
    };
    let project = Path::new(".");
    let expected = if expected.is_empty() {
        QuipuConfig::default().store_path
    } else {
        expected.into()
    };
    assert_eq!(QuipuConfig::load(project).store_path, expected);
    assert_eq!(
        QuipuConfig::load_strict(project).unwrap().store_path,
        expected
    );
}

#[test]
fn project_and_home_precedence_and_migration() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let project = root.path().join("project");
    fs::create_dir(&project).unwrap();
    let check = |expected: &str| {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "read_settings", "--nocapture"])
            .current_dir(&project)
            .env("HOME", &home)
            .env("QUIPU_TEST_EXPECTED_FILE", expected)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stderr).unwrap()
    };
    assert!(check("").is_empty());
    for (scope, legacy, current) in [
        (
            "--home",
            home.join(".config/bobbin/config.toml"),
            home.join(".config/quipu/config.toml"),
        ),
        (
            "--project",
            project.join(".bobbin/config.toml"),
            project.join(".quipu/config.toml"),
        ),
    ] {
        fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        let old = format!("[quipu]\nstore_path = '{scope}'\n");
        fs::write(&legacy, &old).unwrap();
        assert_eq!(check(scope).matches("using deprecated").count(), 1);
        let migrate = || {
            Command::new("python3")
                .arg(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/scripts/migrate-config.py"
                ))
                .arg(scope)
                .arg(&legacy)
                .current_dir(&project)
                .env("HOME", &home)
                .output()
                .unwrap()
        };
        let output = migrate();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(fs::read_to_string(&current).unwrap(), old);
        assert_eq!(fs::read_to_string(&legacy).unwrap(), old);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&current).unwrap().permissions().mode() & 0o077,
                0
            );
        }
        fs::write(&current, "[quipu]\nstore_path = 'new'\n").unwrap();
        assert!(!migrate().status.success());
        assert_eq!(check("new").matches("Ignoring deprecated").count(), 1);
        fs::remove_file(legacy).unwrap();
        assert!(check("new").is_empty());
    }
}

#[test]
fn invalid_new_project_config_does_not_silently_start_server_on_legacy() {
    let root = tempfile::tempdir().unwrap();
    for (directory, data) in [
        (".quipu", "secret = ["),
        (".bobbin", "[quipu]\nstore_path = 'legacy'"),
    ] {
        let dir = root.path().join(directory);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("config.toml"), data).unwrap();
    }
    let error = QuipuConfig::load_strict(root.path())
        .unwrap_err()
        .to_string();
    assert!(error.contains(".quipu"));
    assert!(!error.contains("secret"));
    assert_eq!(
        QuipuConfig::load(root.path()).store_path,
        Path::new("legacy")
    );
}

#[test]
fn legacy_file_without_quipu_table_is_not_a_quipu_configuration() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let project = root.path().join("project");
    let write = |path: std::path::PathBuf, data: &str| {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    };
    let check = |expected: &str| {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "read_settings", "--nocapture"])
            .current_dir(&project)
            .env("HOME", &home)
            .env("QUIPU_TEST_EXPECTED_FILE", expected)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stderr).unwrap()
    };
    let other_tool = "[index]\nexclude = ['target']\n";

    // Only another tool's settings: defaults, and nothing to migrate.
    write(project.join(".bobbin/config.toml"), other_tool);
    assert_eq!(check(""), "");
    // They do not hide a legacy or a migrated user file.
    write(
        home.join(".config/bobbin/config.toml"),
        "[quipu]\nstore_path = 'legacy-user'\n",
    );
    assert_eq!(check("legacy-user").matches("using deprecated").count(), 1);
    write(home.join(".config/bobbin/config.toml"), other_tool);
    write(
        home.join(".config/quipu/config.toml"),
        "[quipu]\nstore_path = 'user'\n",
    );
    assert_eq!(check("user"), "");
    // After migration the other tool keeps its own file without a message.
    write(
        project.join(".quipu/config.toml"),
        "[quipu]\nstore_path = 'project'\n",
    );
    assert_eq!(check("project"), "");
}
