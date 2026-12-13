"""使用临时目录验证拒绝规则，正常 PE 在 Windows 构建时验证。"""
from unittest import TestCase
from tempfile import TemporaryDirectory
from pathlib import Path
from zipfile import ZipFile
from package_zip import EXE, LICENSE, SUM, verify, digest


class PackageTests(TestCase):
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
