"""临时 Git 远端与内存 Release，覆盖中断后从新工作区接续。"""
import os
import subprocess
from pathlib import Path
from unittest.mock import patch
import test_version
import publish as p


class Handoff(test_version.VersionTests):
    """继承临时仓库夹具，模拟两个互不共享对象库的任务。"""
    def test_bundle(self):
        root = Path.cwd()
        self.addCleanup(os.chdir,root)
        target = root/"fresh"
        p.git("clone","--quiet","--no-local",".",str(target))
        base = p.git("rev-parse","HEAD")
        tag, body, files = p.plan("minor","")
        for name,content in files.items():
            Path(name).write_bytes(content.encode())
        p.git("commit","-am","发布 Promptly "+tag)
        commit = p.git("rev-parse","HEAD")
        p.git("update-ref",p.REF,commit)
        p.git("bundle","create","commit.bundle",p.REF,"^"+base)
        data = dict(base=base,commit=commit,tag=tag,body=body,mode="minor",previous="")
        os.chdir(target)
        p.restore(data,root)
        with self.assertRaises(ValueError):
            p.restore(dict(data,body="错误"),root)
        # 用独立裸库验证首次原子推送、权限拒绝、分支前进与续发。
        p.git("init","--bare",str(root/"remote.git"))
        p.git("remote","set-url","origin",str(root/"remote.git"))
        p.git("push","origin",base+":refs/heads/main")
        hook = root/"remote.git/hooks/pre-receive"
        hook.write_bytes(b"#!/bin/sh\nexit 1\n")
        hook.chmod(0o755)
        with self.assertRaises(subprocess.CalledProcessError):
            p.push(data,"main",False)
        self.assertEqual(p.git("ls-remote","origin","refs/heads/main").split()[0],base)
        hook.unlink()
        p.push(data,"main",False)
        p.git("checkout","--detach",commit)
        p.git("-c","user.email=test@example.invalid","-c","user.name=test","commit","--allow-empty","-m","后续修改")
        p.git("push","origin","HEAD:refs/heads/main")
        p.push(data,"main",True)
        with self.assertRaises(ValueError):
            p.push(dict(data,commit=base),"main",True)
        with self.assertRaises(ValueError):
            p.push(dict(data,tag="v8.0.0"),"main",False)
        p.git("tag",tag,commit)
        with self.assertRaises(ValueError):
            p.previous_release({})
        Path(p.LOG).write_text(f"# 更新记录\n\n## {tag}\n\n已放弃发布\n",encoding="utf8")
        self.assertEqual(p.previous_release({}),"")

    def test_partial(self):
        tag="v0.5.0"
        item=dict(draft=True,prerelease=False,assets=[],html_url="test")
        names=["Promptly-v0.5.0-windows-x64.zip",p.SUM]
        for name in names:
            Path(name).write_text(name)
        data=dict(tag=tag,body="首版",hashes={n:p.digest(Path(n)) for n in names})
        writes=[]
        def fake(_,op,*args):
            """第一次上传中断后保留已有附件。"""
            if op=="download":
                for name in names:
                    Path(args[-1],name).write_text(name)
                return
            writes.append(op)
            if op=="create":
                item["body"]=args[-1]
            elif op=="upload":
                item["assets"].append(dict(name=Path(args[-1]).name,state="uploaded"))
                if len(item["assets"])==1:
                    raise InterruptedError()
            elif op=="edit":
                item["draft"]=False
        with patch.object(p,"gh",fake),patch.object(p,"releases",lambda:{tag:item}):
            with self.assertRaises(InterruptedError):
                p.deliver(data,Path("."),None)
            self.assertTrue(item["draft"])
            p.deliver(data,Path("."),item)
            p.deliver(data,Path("."),item)
            self.assertEqual(writes,["create","upload","upload","edit"])
