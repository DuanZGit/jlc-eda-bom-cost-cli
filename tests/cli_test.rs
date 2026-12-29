//! 集成测试（离线部分）：直接调用编译出的 CLI 二进制

use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_jlc-bom-cost")
}

const PROJ: &str = "examples/555呼吸灯-锂电TypeC充电";

#[test]
fn bom_example_project_text() {
    let out = Command::new(bin()).args(["bom", PROJ]).output().expect("run cli");
    assert!(out.status.success(), "exit={:?}", out.status);
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("器件种类 20"), "got: {s}");
    assert!(s.contains("位号 27"), "got: {s}");
    assert!(s.contains("C15415"));
    assert!(s.contains("C504549"));
    assert!(s.contains("R4,R5,R8"));
}

#[test]
fn bom_example_project_json() {
    let out = Command::new(bin())
        .args(["bom", PROJ, "--json"])
        .output()
        .expect("run cli");
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid json");
    assert_eq!(v["items"].as_array().unwrap().len(), 20);
    assert_eq!(v["total_designators"], 27);
    let items = v["items"].as_array().unwrap();
    let c1 = items
        .iter()
        .find(|i| i["designators"].as_array().unwrap().iter().any(|d| d == "C1"))
        .expect("C1 present");
    assert_eq!(c1["quantity"], 4);
    assert_eq!(c1["lcsc"], "C15415");
    assert_eq!(c1["value"], "10µF");
}

#[test]
fn broken_project_fails_with_clear_error() {
    let out = Command::new(bin())
        .args(["bom", "tests/fixtures/broken.eprj3"])
        .output()
        .expect("run cli");
    assert_eq!(out.status.code(), Some(1));
    let s = String::from_utf8_lossy(&out.stderr);
    assert!(s.contains("未在工程中找到任何器件"), "stderr: {s}");
}

#[test]
fn missing_path_fails() {
    let out = Command::new(bin())
        .args(["bom", "does/not/exist.eprj3"])
        .output()
        .expect("run cli");
    assert_eq!(out.status.code(), Some(1));
    let s = String::from_utf8_lossy(&out.stderr);
    assert!(s.contains("工程路径不存在"), "stderr: {s}");
}

#[test]
fn offline_without_cache_reports_error_not_fake_price() {
    let out = Command::new(bin())
        .args([
            "analyze",
            PROJ,
            "--qty",
            "10",
            "--offline",
            "--cache",
            "tests/_out/nonexistent_cache",
            "--no-alternatives",
            "--json",
        ])
        .output()
        .expect("run cli");
    assert_eq!(out.status.code(), Some(4));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid json");
    assert_eq!(v["failed_lines"], 20);
    assert_eq!(v["quoted_lines"], 0);
    assert_eq!(v["total_usd"], 0.0);
    let lines = v["lines"].as_array().unwrap();
    assert!(lines
        .iter()
        .all(|l| l["lookup_error"].as_str().unwrap_or("").contains("离线模式且无缓存")));
}
