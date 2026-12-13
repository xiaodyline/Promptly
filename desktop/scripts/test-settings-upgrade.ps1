#requires -Version 7.0
# 对同一份合成数据库交替运行两版 Store。凭据只测试独立临时条目。
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path $PSScriptRoot -Parent)
try {
    $dir = Join-Path $PWD ('src-tauri/target/upgrade-' + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path "$dir/src" | Out-Null
    git show 5372079:desktop/src-tauri/src/store.rs | Set-Content "$dir/src/previous.rs" -Encoding utf8
    if ($LASTEXITCODE -ne 0) { throw '缺少 0.4.0 基线' }
    git diff --exit-code 5372079 -- src-tauri/src/credentials.rs
    if ($LASTEXITCODE -ne 0) { throw '凭据实现已变化，需重新检查兼容性' }
    Copy-Item src-tauri/src/store.rs "$dir/src/current.rs"
    Copy-Item src-tauri/Cargo.lock "$dir/Cargo.lock"
    $source = Get-Content -Raw -Encoding utf8 src-tauri/src/model.rs
    $source.Substring($source.IndexOf('use serde::'), $source.IndexOf('#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]') - $source.IndexOf('use serde::')) | Set-Content "$dir/src/model.rs"
    @'
[package]
name="promptly-upgrade-test"
version="0.0.0"
edition="2024"
[workspace]
[dependencies]
serde={version="1",features=["derive"]}
serde_json="1"
rusqlite={version="0.37",features=["bundled"]}
'@ | Set-Content "$dir/Cargo.toml"
    @'
#![allow(dead_code,unused_imports)]
mod current;
mod previous;
mod model;
fn main() {
    use model::{Effort,Provider};
    let path=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixture.sqlite3");
    assert!(!path.exists());
    {
        let s=previous::Store::open(&path).unwrap();
        assert_eq!(s.settings().unwrap().opacity,95);
        s.save_profile(Provider::DeepSeek,"deepseek-flash",Effort::High,true).unwrap();
        s.save_opacity(91).unwrap();
        s.save_popup_enabled(true).unwrap();
        s.save_generation(s.history_permit().unwrap(),"原文","正文","polish","demo",&["问题".into()]).unwrap();
    }
    for restart in [false,true] {
        let s=current::Store::open(&path).unwrap();
        let cfg=s.settings().unwrap();
        assert_eq!(cfg.popup_auto_copy,!restart);
        assert!(cfg.popup_enabled && cfg.history_enabled && cfg.opacity==91);
        assert_eq!(cfg.model,"deepseek-flash");
        let page=s.filtered_history("",None,Some("enhance")).unwrap();
        assert_eq!(page.items[0].mode,"polish");
        assert_eq!(page.items[0].questions,["问题"]);
        s.save_popup_auto_copy(false).unwrap();
    }
    let s=previous::Store::open(&path).unwrap();
    let cfg=s.settings().unwrap();
    assert!(cfg.popup_enabled && cfg.history_enabled && cfg.opacity==91);
    assert_eq!(cfg.profiles[&Provider::DeepSeek].effort,Effort::High);
    let page=s.history_page("",None).unwrap();
    assert_eq!(page.items[0].mode,"polish");
    assert_eq!(page.items[0].result,"正文");
    assert_eq!(page.items[0].questions,["问题"]);
    println!("0.4.0 → 新版 → 重启 → 0.4.0 的配置和历史回读通过");
}
'@ | Set-Content "$dir/src/main.rs"
    cargo run --offline --manifest-path "$dir/Cargo.toml" --target-dir src-tauri/target
    if ($LASTEXITCODE -ne 0) { throw '存储回归失败' }
    cargo test --locked --manifest-path src-tauri/Cargo.toml --lib windows_credential_store_roundtrip_with_temporary_entry
    if ($LASTEXITCODE -ne 0) { throw '隔离凭据读写失败' }
} finally { Pop-Location }
