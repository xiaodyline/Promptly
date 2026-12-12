#requires -Version 7.0
# 在不执行安装器、不解包到磁盘的前提下，核对本次 Windows 发布产物。
param([string]$SevenZip = (Join-Path $env:ProgramFiles '7-Zip/7z.exe'))
$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent $PSScriptRoot
$version = (Get-Content -LiteralPath (Join-Path $root 'package.json') -Raw -Encoding utf8 | ConvertFrom-Json).version
$release = Join-Path $root 'src-tauri/target/release'
$program = Get-Item -LiteralPath (Join-Path $release 'promptly.exe')
$installer = Get-Item -LiteralPath (Join-Path $release "bundle/nsis/Promptly_${version}_x64-setup.exe")
$archiver = Get-Item -LiteralPath $SevenZip

foreach ($file in $program, $installer) {
    $meta = $file.VersionInfo
    if ($meta.ProductName -ne 'Promptly' -or $meta.ProductVersion -ne $version -or $meta.FileVersion -ne $version) {
        throw "$($file.Name) 的产品名称或版本与 Promptly $version 不一致"
    }
}

# NSIS 引导程序本身可以是 32 位，只检查最终交付给用户的桌面程序架构。
$stream = [IO.File]::OpenRead($program.FullName)
try {
    $reader = [Reflection.PortableExecutable.PEReader]::new($stream)
    if ($reader.PEHeaders.CoffHeader.Machine -ne 'Amd64' -or $reader.PEHeaders.PEHeader.Subsystem -ne 'WindowsGui') {
        throw '发布程序必须为 Windows x64 图形应用'
    }
} finally {
    if ($reader) { $reader.Dispose() }
    $stream.Dispose()
}

# t 检查 7-Zip 可读取的压缩内容。x -so 只输出目标文件字节，避免文本管道改变二进制内容。
& $archiver.FullName t -bso0 $installer.FullName
if ($LASTEXITCODE -ne 0) { throw '无法校验 NSIS 安装包内容' }
$info = [Diagnostics.ProcessStartInfo]::new()
$info.FileName = $archiver.FullName
foreach ($argument in 'x', '-so', $installer.FullName, $program.Name) {
    $info.ArgumentList.Add($argument)
}
$info.UseShellExecute = $false
$info.CreateNoWindow = $true
$info.RedirectStandardOutput = $true
$info.RedirectStandardError = $true
$process = [Diagnostics.Process]::Start($info)
try {
    # 并行排空错误管道，防止解压错误过多时阻塞读取主输出。
    $errors = $process.StandardError.ReadToEndAsync()
    $payload = (Get-FileHash -InputStream $process.StandardOutput.BaseStream -Algorithm SHA256).Hash
    $process.WaitForExit()
    if ($process.ExitCode -ne 0) { throw "读取包内程序失败 $($errors.GetAwaiter().GetResult())" }
} finally {
    $process.Dispose()
}
$expected = (Get-FileHash -LiteralPath $program.FullName -Algorithm SHA256).Hash
if ($expected -ne $payload) { throw '安装包内程序与本次生成的可执行文件不一致' }
[PSCustomObject]@{
    Version = $version
    Program = $program.Name
    ProgramSHA256 = $expected
    PackagedProgramSHA256 = $payload
    Installer = $installer.Name
    InstallerSHA256 = (Get-FileHash -LiteralPath $installer.FullName -Algorithm SHA256).Hash
}
