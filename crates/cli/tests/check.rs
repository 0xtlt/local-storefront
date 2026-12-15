//! `lsf check`: CLI error reporting when `--theme` is missing or points to a file.

use std::path::Path;
use std::process::Command;

#[test]
fn check_with_missing_or_file_theme_prints_theme_flag_hint() {
    let missing =
        std::env::temp_dir().join(format!("lsf-check-missing-theme-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&missing);

    let output = Command::new(env!("CARGO_BIN_EXE_lsf"))
        .arg("--theme")
        .arg(&missing)
        .arg("check")
        .env_remove("LSF_THEME")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("does not exist"), "{stderr}");
    assert!(
        stderr.contains("give `--theme` the folder of a theme"),
        "{stderr}"
    );

    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let output = Command::new(env!("CARGO_BIN_EXE_lsf"))
        .arg("--theme")
        .arg(&file)
        .arg("check")
        .env_remove("LSF_THEME")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("not a directory"), "{stderr}");
    assert!(
        stderr.contains("give `--theme` the folder of a theme"),
        "{stderr}"
    );
}
