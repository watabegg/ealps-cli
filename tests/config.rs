use std::{fs, path::Path, process::Command};

fn status(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ealps"));
    cmd.env_clear()
        .env("HOME", home)
        .current_dir(home)
        .args(["auth", "status"]);
    cmd
}

fn fixture(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        path,
        "ACSU_LOGIN_ID=demo\nACSU_LOGIN_PASSWORD=example\nACSU_LOGIN_MULTIFACTOR=sample\n",
    )
    .unwrap();
}

#[test]
fn default_and_xdg_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let xdg = root.join("xdg");
    fixture(&root.join(".config/ealps/env"));
    assert!(status(root).output().unwrap().status.success());
    fs::create_dir_all(xdg.join("ealps")).unwrap();
    fs::write(xdg.join("ealps/env"), "incomplete").unwrap();
    assert!(
        !status(root)
            .env("XDG_CONFIG_HOME", &xdg)
            .output()
            .unwrap()
            .status
            .success()
    );
    fixture(&xdg.join("ealps/env"));
    assert!(
        status(root)
            .env("XDG_CONFIG_HOME", xdg)
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn explicit_overrides_never_fall_back() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fixture(&root.join("custom"));
    assert!(
        status(root)
            .env("EALPS_ENV_FILE", "custom")
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        status(root)
            .env("EALPS_ENV_FILE", "missing")
            .args(["--env-file", "custom"])
            .output()
            .unwrap()
            .status
            .success()
    );
    fixture(&root.join(".config/ealps/env"));
    let out = status(root)
        .env("EALPS_ENV_FILE", "custom")
        .args(["--env-file", "missing"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .contains("env_file_unreadable")
    );
}
