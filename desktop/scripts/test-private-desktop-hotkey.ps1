#requires -Version 7.0
param([switch]$FocusProbe)
$ErrorActionPreference = 'Stop'
$desktopRoot = Split-Path -Parent $PSScriptRoot
Push-Location $desktopRoot
try {
    $messages = & cargo build --manifest-path ../tools/native-selection-probe/Cargo.toml --message-format=json
    if ($LASTEXITCODE -ne 0) { throw '无法编译快捷键探针' }
    $artifact = $messages | ForEach-Object { $_ | ConvertFrom-Json } | Where-Object {
        $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'promptly-native-selection-probe' -and $_.executable
    } | Select-Object -Last 1
    if (-not $artifact) { throw '无法找到快捷键探针' }
    # 只建立网络凭据隔离会话；探针不发请求，也不操作交互剪贴板。
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $artifact.executable
    $info.ArgumentList.Add('--private-desktop-hotkey')
    $info.Environment['PROMPTLY_PRIVATE_DESKTOP_HOTKEY'] = '1'
    if ($FocusProbe) {
        $worker = Join-Path $desktopRoot 'src-tauri/target/release/promptly.exe'
        if (-not (Test-Path -LiteralPath $worker -PathType Leaf)) { throw '缺少发布版选区工作进程，请先构建' }
        # 固定位置可能仍有上一版产物，不能把旧程序的检查结果计入当前版本。
        $targetVersion = (Get-Content -LiteralPath (Join-Path $desktopRoot 'package.json') -Raw -Encoding utf8 | ConvertFrom-Json).version
        $actualVersion = (Get-Item -LiteralPath $worker).VersionInfo.ProductVersion
        if ($actualVersion -ne $targetVersion) {
            throw "选区工作进程版本为 $actualVersion，请先构建 $targetVersion 再运行焦点检查"
        }
        $info.Environment['PROMPTLY_PRIVATE_FOCUS_TEST'] = '1'
        $info.Environment['PROMPTLY_PRIVATE_FOCUS_WORKER'] = $worker
    }
    $info.UserName = 'PromptlySyntheticTest'
    $info.Domain = '.'
    $info.PasswordInClearText = 'not-a-real-password'
    $info.UseCredentialsForNetworkingOnly = $true
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $process = [Diagnostics.Process]::Start($info)
    if (-not $process.WaitForExit(15000)) {
        $process.Kill()
        $process.WaitForExit()
        throw '快捷键探针超时'
    }
    $output = $process.StandardOutput.ReadToEnd()
    $errors = $process.StandardError.ReadToEnd()
    if ($output) { Write-Output $output }
    if ($errors) { Write-Output $errors }
    if ($process.ExitCode -ne 0) { throw "快捷键测试失败，退出码：$($process.ExitCode)" }
} finally {
    Pop-Location
}
