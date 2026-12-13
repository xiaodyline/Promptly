"""仅打包 Windows x64 GUI 程序和许可，在解压前检查所有路径。"""
import hashlib
import json
import os
import subprocess
import tempfile
from pathlib import Path
from zipfile import ZipFile, ZIP_DEFLATED
from version import require

EXE = "Promptly/Promptly.exe"
LICENSE = "Promptly/LICENSE"
SUM = "SHA256SUMS.txt"


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def check_program(path, version):
    """用 Windows 文件资源核对两个版本字段，并拒绝其他架构和控制台程序。"""
    subprocess.run(["pwsh","-NoProfile","-NonInteractive","-Command",r"""
$ErrorActionPreference = 'Stop'
$file = Get-Item -LiteralPath $env:CHECK_PROGRAM
$meta = $file.VersionInfo
if ($meta.ProductName -ne 'Promptly' -or $meta.FileVersion -ne $env:CHECK_VERSION -or
    $meta.ProductVersion -ne $env:CHECK_VERSION) { throw '程序版本不一致' }
$reader = [Reflection.PortableExecutable.PEReader]::new($file.OpenRead())
try {
    if ($reader.PEHeaders.CoffHeader.Machine -ne 'Amd64' -or
        $reader.PEHeaders.PEHeader.Subsystem -ne 'WindowsGui') { throw '架构不匹配' }
} finally { $reader.Dispose() }
"""], check=True, env=dict(os.environ, CHECK_VERSION=version, CHECK_PROGRAM=str(path.resolve())))


def verify(path, version, original=None):
    """白名单按精确路径和数量检查，避免重复条目、路径穿越及额外文件。"""
    require(path.name == f"Promptly-v{version}-windows-x64.zip", "文件名错误")
    require(path.with_name(SUM).read_text(encoding="ascii") == f"{digest(path)}  {path.name}\n", "ZIP 摘要不一致")
    with ZipFile(path) as archive, tempfile.TemporaryDirectory(prefix="核验 程序 ") as tmp:
        require(sorted(archive.namelist()) == [LICENSE, EXE], "压缩包清单不符")
        require(all(0 < item.file_size < 256*1024**2 for item in archive.infolist()), "条目大小异常")
        # Git 检出时可能将 LF 转为 CRLF。仅比较许可文本时统一换行，包与 EXE 仍逐字节校验。
        expected = Path("LICENSE").read_bytes().replace(b"\r\n", b"\n")
        require(archive.read(LICENSE).replace(b"\r\n", b"\n") == expected, "许可内容不符")
        program = Path(tmp, "Promptly.exe")
        program.write_bytes(archive.read(EXE))
        if original:
            require(digest(program) == digest(original), "程序被替换")
        check_program(program, version)


def package(out):
    """从空目录生成 ZIP，避免上次构建残留进入发布物。"""
    version = json.loads(Path("desktop/package.json").read_bytes())["version"]
    original = Path("desktop/src-tauri/target/release/promptly.exe")
    out.mkdir(exist_ok=True, parents=True)
    require(not any(out.iterdir()), "输出目录必须为空")
    path = out / f"Promptly-v{version}-windows-x64.zip"
    with ZipFile(path, "x", ZIP_DEFLATED) as archive:
        archive.write(original, EXE)
        archive.write("LICENSE", LICENSE)
    (out/SUM).write_bytes(f"{digest(path)}  {path.name}\n".encode())
    verify(path, version, original)
    return path


if __name__ == "__main__":
    import sys
    print(package(Path(sys.argv[1])))
