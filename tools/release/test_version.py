"""在临时仓库验证版本与日志，不修改开发分支。"""
import os
import shutil
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from version import FILES, LOG, bump, git, plan


class VersionTests(unittest.TestCase):
    def setUp(self):
        """复制真实清单并建立独立提交历史。"""
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        for file in [*FILES, LOG, "docs/first-release.md"]:
            dest = Path(tmp.name, file)
            dest.parent.mkdir(exist_ok=True, parents=True)
            shutil.copyfile(file, dest)
        self.addCleanup(os.chdir, Path.cwd())
        os.chdir(tmp.name)
        Path(LOG).write_text("# 更新记录\n",encoding="utf8")
        git("init","-b","main")
        git("config","user.name","test")
        git("config","user.email","test@example.invalid")
        git("add",".")
        git("commit","-m","起点")

    def test_versions(self):
        self.assertEqual([bump("0.4.0",m) for m in ("current","patch","minor","major")],
                         ["0.4.0","0.4.1","0.5.0","1.0.0"])
        tag, body, files = plan("minor","")
        self.assertEqual(set(files),set([*FILES,LOG]))
        self.assertIn(body,files[LOG])
        Path(LOG).write_text(files[LOG],encoding="utf8")
        with self.assertRaises(ValueError):
            plan("minor","")
        Path(LOG).write_text("# 更新记录\n",encoding="utf8")
        Path(FILES[-1]).write_text("",encoding="utf8")
        with self.assertRaises(ValueError):
            plan("patch","")

    def test_history(self):
        git("tag","v0.1.0")
        git("checkout","-qb","topic")
        git("commit","--allow-empty","-m","fix: 修改 [按钮] <test>")
        git("checkout","-q","main")
        git("merge","--no-ff","topic","-m","合并")
        git("commit","--allow-empty","-m","直接提交")
        Path(LOG).write_text("# 更新记录\n\n## v0.1.0\n旧版\n",encoding="utf8")
        _, body, files = plan("minor","v0.1.0")
        self.assertIn(r"修改 \[按钮\] \<test\>",body)
        self.assertIn("直接提交",body)
        self.assertNotIn("合并",body)
        self.assertIn("旧版",files[LOG])
        self.assertEqual(files[LOG].count(body),1)
