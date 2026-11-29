//! End-to-end checks of `mmbkgd` against the original data (skipped unless
//! `MM_CONTENT_DIR` is set).

use std::process::Command;

fn mmbkgd() -> Command {
    Command::new(env!("CARGO_BIN_EXE_mmbkgd"))
}

#[test]
fn list_and_render() {
    if std::env::var_os("MM_CONTENT_DIR").is_none() {
        eprintln!("skipping: set MM_CONTENT_DIR to run");
        return;
    }
    let out = mmbkgd().arg("list").output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("Background"), "{text}");

    let dir = std::env::temp_dir().join(format!("mmbkgd-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let png = dir.join("view.png");
    let st = mmbkgd()
        .args(["render", "0", "--cam", "1", "-o"])
        .arg(&png)
        .status()
        .unwrap();
    assert!(st.success());
    let bytes = std::fs::read(&png).unwrap();
    assert!(bytes.starts_with(b"\x89PNG"));
    let st = mmbkgd()
        .args(["render", "no-such-background", "-o"])
        .arg(&png)
        .status()
        .unwrap();
    assert!(!st.success());
    std::fs::remove_dir_all(&dir).ok();
}
