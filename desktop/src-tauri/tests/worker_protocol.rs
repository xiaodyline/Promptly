use std::io::Write;
use std::process::{Command, Stdio};

// 无目标句柄时不得读取前台应用，也不能启动桌面窗口。
#[test]
fn selection_worker_rejects_missing_target() {
    let output = Command::new(env!("CARGO_BIN_EXE_promptly"))
        .args(["--promptly-selection-worker", "0", "preflight"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["status"], "unavailable");
    assert!(response["text"].is_null());
}

// 调试采集入口必须先验证独立窗口站，拒绝时不能读取交互剪贴板。
#[cfg(all(debug_assertions, feature = "private-desktop-test"))]
#[test]
fn isolated_capture_rejects_unverified_stations() {
    for station in [None, Some("WinSta0"), Some("promptly-unrelated-station")] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_promptly"));
        command.arg("--promptly-isolated-capture-test");
        command.env_remove("PROMPTLY_TEST_EXPECTED_STATION");
        if let Some(station) = station {
            command.env("PROMPTLY_TEST_EXPECTED_STATION", station);
        }
        let output = command.output().unwrap();
        assert!(output.status.success());
        let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(response["status"], "error");
        assert_eq!(response["error"], "测试窗口站或焦点不匹配");
        assert!(response.get("captured").is_none());
    }
}

// 无效请求只返回错误，不应访问或修改真实系统剪贴板。
#[test]
fn clipboard_worker_rejects_invalid_request() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_promptly"))
        .arg("--promptly-clipboard-worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"action":"invalid"}"#)
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["status"], "error");
}
