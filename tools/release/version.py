"""从仓库根目录生成候选版本。只允许改动应用版本和更新记录。"""
import json
import re
import subprocess
from pathlib import Path

LOG = "CHANGELOG.md"
FILES = ["desktop/" + f for f in (
    "package.json", "package-lock.json", "src-tauri/tauri.conf.json",
    "src-tauri/Cargo.toml", "src-tauri/Cargo.lock"
)]
VERSION = r"(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)"


def require(ok, msg):
    """发布检查不能受 Python 优化开关影响。"""
    if not ok:
        raise ValueError(msg)


def git(*args):
    """以参数数组执行 Git，标题与版本从不拼接为命令。"""
    return subprocess.check_output(["git", *args], encoding="utf8").strip()


def bump(old, mode):
    """仅接受稳定版本，进位后将低位归零。"""
    require(re.fullmatch(VERSION, old), "版本格式无效")
    if mode == "current":
        return old
    i = ("major", "minor", "patch").index(mode)
    parts = list(map(int, old.split(".")))
    parts[i] += 1
    return ".".join(map(str, parts[:i+1] + [0]*(2-i)))


def manifests(old, new):
    """限定根包和 Cargo 应用块，保留换行、缩进及第三方依赖版本。"""
    result = {}
    for i, name in enumerate(FILES):
        text = Path(name).read_bytes().decode()
        if i < 3:
            obj = json.loads(text)
            require(obj["version"] == old, name)
            if i == 1:
                require(obj["packages"][""]["version"] == old, name)
            pattern = r'(?m)^((?:  ' + (r'|      ' if i == 1 else '') + r')"version": ")' + re.escape(old) + '"'
            updated, count = re.subn(pattern, lambda m: m[1]+new+'"', text, count=2 if i == 1 else 1)
            parsed = json.loads(updated)
            obj["version"] = new
            if i == 1:
                obj["packages"][""]["version"] = new
            require(parsed == obj, "锁文件格式变化，拒绝改动依赖")
        else:
            pattern = r'(?m)^(\[+package\]+\r?\nname = "promptly"\r?\nversion = ")' + re.escape(old) + '"'
            updated, count = re.subn(pattern, lambda m: m[1]+new+'"', text)
        require(count == (2 if i == 1 else 1), name + " 版本不一致")
        result[name] = updated
    return result


def notes(previous, tag):
    """首版采用审核摘要，后续只收录上次正式标签之后的非合并提交。"""
    if not previous:
        return Path("docs/first-release.md").read_text(encoding="utf8").strip()
    require(re.fullmatch("v"+VERSION, previous), "无效基准")
    git("merge-base", "--is-ancestor", previous, "HEAD")
    groups = {}
    labels = dict(feat="新功能", fix="问题修复", ui="界面", perf="性能", docs="文档",
                  refactor="重构", test="测试", chore="维护")
    for line in git("log", "--no-merges", "--format=%s", previous+"..HEAD").splitlines():
        if line.startswith("发布 Promptly v"):
            continue
        require(not re.search(r"(?i)sk-[\w-]{15}|gh[pousr]_|github_pat_|[\w.+-]+@[\w.-]+\.\w+|(?:password|token)\s*[:=]", line),
                "提交标题可能含敏感内容")
        prefix, sep, title = line.partition(":")
        key = prefix.split("(")[0] if sep else ""
        safe = re.sub(r"([\\<>&\x60*_\[\]@#!|~])", r"\\\1", title.strip() if key in labels else line)
        groups.setdefault(labels.get(key, "其他改动"), []).append("- "+safe)
    body = "\n\n".join("### "+k+"\n\n"+"\n".join(v) for k,v in groups.items())
    return (body + "\n\n[完整变更](https://github.com/xiaodyline/Promptly/compare/"+previous+"..."+tag+")").strip()


def plan(mode, previous):
    """所有检查完成后才允许写文件，避免清单漂移时留下半次升版。"""
    old = json.loads(Path(FILES[0]).read_bytes())["version"]
    version = bump(old, mode)
    tag = "v"+version
    history = Path(LOG).read_text(encoding="utf8")
    require(history.startswith("# 更新记录\n") and "\n## "+tag+"\n" not in history, "重复版本或日志格式错误")
    files = manifests(old, version)
    body = notes(previous, tag)
    files[LOG] = "# 更新记录\n\n## "+tag+"\n\n"+body+"\n\n"+history.split("\n",1)[1].lstrip()
    files[LOG] = files[LOG].rstrip()+"\n"
    return tag, body, files


if __name__ == "__main__":
    import sys
    tag, body, changes = plan(sys.argv[1], sys.argv[2] if len(sys.argv)>2 else "")
    require(not git("tag","-l",tag), "标签已存在")
    print(tag, body, *changes, sep="\n")
