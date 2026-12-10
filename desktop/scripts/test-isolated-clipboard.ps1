#requires -Version 7.0
param([switch]$Notepad)
$ErrorActionPreference = 'Stop'
$desktopRoot = Split-Path -Parent $PSScriptRoot
Push-Location $desktopRoot
try {
    # 从 Cargo 结构化输出取得当前程序，避免运行过期二进制。
    if ($Notepad) {
        $messages = & cargo build --manifest-path ../tools/native-selection-probe/Cargo.toml --message-format=json
        if ($LASTEXITCODE -ne 0) { throw '无法编译隔离记事本探针' }
        $artifact = $messages | ForEach-Object { $_ | ConvertFrom-Json } | Where-Object {
            $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'promptly-native-selection-probe' -and $_.executable
        } | Select-Object -Last 1
    } else {
        $messages = & cargo test --manifest-path src-tauri/Cargo.toml --lib --no-run --message-format=json
        if ($LASTEXITCODE -ne 0) { throw '无法编译隔离测试' }
        $artifact = $messages | ForEach-Object { $_ | ConvertFrom-Json } | Where-Object {
            $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'promptly_lib' -and $_.profile.test -and $_.executable
        } | Select-Object -Last 1
    }
    if (-not $artifact) { throw '无法找到隔离测试程序' }
    $appMessages = & cargo build --manifest-path src-tauri/Cargo.toml --bin promptly --features private-desktop-test --message-format=json
    if ($LASTEXITCODE -ne 0) { throw '无法编译剪贴板子进程' }
    $appArtifact = $appMessages | ForEach-Object { $_ | ConvertFrom-Json } | Where-Object {
        $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'promptly' -and $_.executable
    } | Select-Object -Last 1
    if (-not $appArtifact) { throw '无法找到剪贴板子进程' }

    # 网络专用的虚构凭据不会经过验证；系统为子进程建立独立登录会话。
    # 子进程仅在新建且验证窗口站不同于交互桌面之后才操作测试剪贴板。
    $info = [System.Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $artifact.executable
    if ($Notepad) {
        $info.ArgumentList.Add('--isolated-notepad')
        $info.Environment['PROMPTLY_ISOLATED_NOTEPAD_TEST'] = '1'
    } else {
        @('--exact', 'clipboard::tests::isolated_clipboard_roundtrip_and_changed_guard', '--ignored', '--nocapture') |
            ForEach-Object { $info.ArgumentList.Add($_) }
        $info.Environment['PROMPTLY_ISOLATED_CLIPBOARD_TEST'] = '1'
    }
    $info.Environment['PROMPTLY_ISOLATED_APP_PATH'] = $appArtifact.executable
    $info.UserName = 'PromptlySyntheticTest'
    $info.Domain = '.'
    $info.PasswordInClearText = 'not-a-real-password'
    $info.UseCredentialsForNetworkingOnly = $true
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true

    if (-not ('PromptlyIsolationSequence' -as [type])) {
        Add-Type -TypeDefinition 'using System.Runtime.InteropServices; public static class PromptlyIsolationSequence { [DllImport("user32.dll")] public static extern uint GetClipboardSequenceNumber(); }'
    }
    $before = [PromptlyIsolationSequence]::GetClipboardSequenceNumber()
    $process = [System.Diagnostics.Process]::Start($info)
    if (-not $process.WaitForExit(30000)) {
        $process.Kill()
        $process.WaitForExit()
        throw '隔离测试超时'
    }
    $output = $process.StandardOutput.ReadToEnd()
    $errors = $process.StandardError.ReadToEnd()
    if ($output) { Write-Output $output }
    if ($errors) { Write-Output $errors }
    if ($process.ExitCode -ne 0) { throw "隔离测试失败，退出码：$($process.ExitCode)" }
    $after = [PromptlyIsolationSequence]::GetClipboardSequenceNumber()
    Write-Output "测试前后交互剪贴板序列号一致：$($before -ne 0 -and $before -eq $after)"
} finally {
    Pop-Location
}
