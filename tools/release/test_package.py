"""使用临时目录验证拒绝规则，正常 PE 在 Windows 构建时验证。"""
from unittest import TestCase
from tempfile import TemporaryDirectory
from pathlib import Path
from zipfile import ZipFile
from package_zip import EXE, LICENSE, SUM, verify, digest


class PackageTests(TestCase):
    def test_checkout_line_endings(self):
        """同一份许可跨平台检出后仍应通过，其他文本变化必须失败。"""
        from unittest.mock import patch
        with TemporaryDirectory() as tmp, patch("package_zip.check_program") as check:
            path = Path(tmp, "Promptly-v1.0.0-windows-x64.zip")
            for ending in (b"\r\n", b"\n"):
                with ZipFile(path, "w") as archive:
                    archive.writestr(EXE, b"test")
                    archive.writestr(LICENSE, Path("LICENSE").read_text(encoding="utf8").encode().replace(b"\n", ending))
                path.with_name(SUM).write_bytes(f"{digest(path)}  {path.name}\n".encode())
                verify(path, "1.0.0")
            self.assertEqual(check.call_count, 2)

    def test_invalid(self):
        with TemporaryDirectory() as tmp:
            path = Path(tmp, "Promptly-v1.0.0-windows-x64.zip")
            for extra in ["../outside", "Promptly/config.json", None]:
                with ZipFile(path, "w") as archive:
                    archive.writestr(EXE,b"invalid")
                    archive.writestr(LICENSE,b"wrong")
                    if extra:
                        archive.writestr(extra,b"x")
                path.with_name(SUM).write_bytes(f"{digest(path)}  {path.name}\n".encode())
                with self.assertRaisesRegex(ValueError,"清单" if extra else "许可"):
                    verify(path,"1.0.0")
            with self.assertRaisesRegex(ValueError,"文件名"):
                verify(path,"1.0.1")
            path.write_bytes(b"corrupt")
            with self.assertRaisesRegex(ValueError,"摘要"):
                verify(path,"1.0.0")
