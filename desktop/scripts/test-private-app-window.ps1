#requires -Version 7.0
param([string]$TestRoot)
$ErrorActionPreference = 'Stop'
$desktopRoot = Split-Path -Parent $PSScriptRoot
Push-Location $desktopRoot
try {
    $messages = & cargo build --manifest-path ../tools/native-selection-probe/Cargo.toml --message-format=json
    if ($LASTEXITCODE -ne 0) { throw '无法编译窗口探针' }
    $artifact = $messages | ForEach-Object { $_ | ConvertFrom-Json } | Where-Object {
        $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'promptly-native-selection-probe' -and $_.executable
    } | Select-Object -Last 1
    if (-not $artifact) { throw '无法找到窗口探针' }
    & npm run tauri build -- --debug --no-bundle --features private-desktop-test
    if ($LASTEXITCODE -ne 0) { throw '无法编译隔离测试程序' }
    $appPath = Join-Path $desktopRoot 'src-tauri/target/debug/promptly.exe'
    if (-not $TestRoot) {
        # 测试目录含合成数据与 WebView 缓存；显式保留，不递归删除。
        $TestRoot = Join-Path ([IO.Path]::GetTempPath()) ("PromptlyAppSmoke-" + [Guid]::NewGuid().ToString('N'))
        New-Item -ItemType Directory -Path $TestRoot -ErrorAction Stop | Out-Null
        New-Item -ItemType Directory -Path (Join-Path $TestRoot 'app') -ErrorAction Stop | Out-Null
        New-Item -ItemType Directory -Path (Join-Path $TestRoot 'webview') -ErrorAction Stop | Out-Null
        New-Item -ItemType File -Path (Join-Path $TestRoot 'promptly-private-test.marker') -Value 'Promptly synthetic private desktop test v1' -ErrorAction Stop | Out-Null
    }
    Write-Output "隔离测试数据将保留在：$TestRoot"
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $artifact.executable
    $info.ArgumentList.Add('--private-app-window')
    $info.Environment['PROMPTLY_PRIVATE_APP_TEST'] = '1'
    $info.Environment['PROMPTLY_PRIVATE_APP_ROOT'] = $TestRoot
    $info.Environment['PROMPTLY_PRIVATE_APP_PATH'] = $appPath
    $info.UserName = 'PromptlySyntheticTest'
    $info.Domain = '.'
    $info.PasswordInClearText = 'not-a-real-password'
    $info.UseCredentialsForNetworkingOnly = $true
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    if (-not ('PromptlyPrivateWindowSequence' -as [type])) {
        Add-Type -TypeDefinition 'using System.Runtime.InteropServices; public static class PromptlyPrivateWindowSequence { [DllImport("user32.dll")] public static extern uint GetClipboardSequenceNumber(); }'
    }
    $before = [PromptlyPrivateWindowSequence]::GetClipboardSequenceNumber()
    $process = [Diagnostics.Process]::Start($info)
    # 双窗口、重启与快捷键冲突分三个独立桌面运行，子探针分别限制各阶段等待。
    $deadline = [DateTime]::UtcNow.AddSeconds(180)
    while (-not $process.WaitForExit(5000)) {
        if ([DateTime]::UtcNow -ge $deadline) { $process.Kill(); $process.WaitForExit(); throw '窗口探针超时' }
    }
    $output = $process.StandardOutput.ReadToEnd()
    $errors = $process.StandardError.ReadToEnd()
    if ($output) { Write-Output $output }
    if ($errors) { Write-Output $errors }
    $after = [PromptlyPrivateWindowSequence]::GetClipboardSequenceNumber()
    Write-Output "测试前后交互剪贴板序列号一致：$($before -ne 0 -and $before -eq $after)"
    if ($process.ExitCode -ne 0) { throw "窗口测试失败，退出码：$($process.ExitCode)" }
} finally { Pop-Location }
