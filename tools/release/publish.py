"""在 GitHub Actions 中交接候选并发布，所有写操作均在验证之后。"""
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path
from version import FILES, LOG, VERSION, git, plan, require
from package_zip import SUM, digest, package, verify

OUT = Path("candidate")
REPO = "xiaodyline/Promptly"
REF = "refs/heads/promptly-candidate"


def gh(*args):
    """只调用固定仓库的 GitHub CLI，失败时中止，不能将网络错误当成空列表。"""
    return subprocess.check_output(["gh", *args], encoding="utf8").strip()


def api(path):
    return json.loads(gh("api", f"repos/{REPO}/{path}"))


def releases():
    """包括草稿与历史正式版，避免分页截断后误判首发。"""
    pages = json.loads(gh("api", "--paginate", "--slurp", f"repos/{REPO}/releases?per_page=100"))
    return {r["tag_name"]: r for page in pages for r in page}


def previous_release(records):
    """只比较默认分支上可达的正式版本。显式放弃的版本不可复用。"""
    log = Path(LOG).read_text(encoding="utf8")
    previous = ""
    for tag in git("tag","--merged","HEAD","--sort=-version:refname").splitlines():
        if not re.fullmatch("v"+VERSION, tag):
            continue
        item = records.get(tag)
        if item and not item["draft"] and not item["prerelease"]:
            previous = tag
            break
        require(f"\n## {tag}\n\n已放弃发布\n" in log, "存在未完成版本 "+tag)
    return previous


def prepare(mode):
    """只读任务生成本地提交，保留恢复所需参数；不写远端。"""
    base = git("rev-parse","HEAD")
    require(base == os.environ["GITHUB_SHA"] and not git("status","--porcelain"),"工作区不干净")
    records = releases()
    previous = previous_release(records)
    tag, body, changes = plan(mode, previous)
    require(not git("tag","-l",tag) and tag not in records,"版本已存在")
    for name, content in changes.items():
        Path(name).write_bytes(content.encode())
    git("add","--",*changes)
    git("-c","user.name=github-actions[bot]","-c","user.email=41898282+github-actions[bot]@users.noreply.github.com",
        "commit","-m","发布 Promptly "+tag)
    Path(os.environ["RUNNER_TEMP"],"candidate.json").write_text(json.dumps(dict(
        base=base, commit=git("rev-parse","HEAD"), mode=mode, previous=previous, tag=tag,
        run=os.environ["GITHUB_RUN_ID"], attempt=os.environ["GITHUB_RUN_ATTEMPT"], repo=REPO,
        body=body)),encoding="utf8")


def pack():
    """只归档版本提交与包，不传递工作区、环境变量或 Git 认证配置。"""
    data = json.loads(Path(os.environ["RUNNER_TEMP"],"candidate.json").read_bytes())
    require(git("rev-parse","HEAD")==data["commit"] and not git("status","--porcelain","--untracked-files=no"),"构建修改了源码")
    path = package(OUT)
    git("update-ref",REF,data["commit"])
    git("bundle","create",str(OUT/"commit.bundle"),REF,"^"+data["base"])
    data["hashes"] = {p.name:digest(p) for p in OUT.iterdir()}
    (OUT/"manifest.json").write_text(json.dumps(data,ensure_ascii=False),encoding="utf8")
    print(data["tag"], data["commit"], path.name, digest(path))


def restore(data, directory):
    """从可信运行导入唯一候选对象，在独立基准目录重新计算预期树。"""
    base, commit = data["base"], data["commit"]
    require(all(re.fullmatch("[a-f0-9]{40}",s) for s in [base,commit]), "无效提交")
    bundle = str(directory/"commit.bundle")
    git("bundle","verify",bundle)
    require(git("bundle","list-heads",bundle)==commit+" "+REF,"候选引用不符")
    git("fetch","--no-tags",bundle,REF)
    require(git("rev-list","--parents","-n","1",commit)==commit+" "+base,"父提交不符")
    with tempfile.TemporaryDirectory() as temp:
        folder = str(Path(temp,"base"))
        git("worktree","add","--detach",folder,base)
        cwd = Path.cwd()
        try:
            os.chdir(folder)
            tag, body, files = plan(data["mode"],data["previous"])
            require(tag==data["tag"] and body==data["body"], "元数据不符")
            for name, content in files.items():
                Path(name).write_bytes(content.encode())
            git("add","--",*FILES,LOG)
            require(git("write-tree")==git("rev-parse",commit+"^{tree}"),"候选包含非预期差异")
        finally:
            os.chdir(cwd)
            git("worktree","remove","--force",folder)


def push(data, branch, published):
    """首次提交要求远端仍是基准。续发仅核对，不重推已存在的标签。"""
    tag, commit, base = data["tag"], data["commit"], data["base"]
    head = "refs/heads/"+branch
    remote = git("ls-remote","origin",head,"refs/tags/"+tag)
    refs = {line.split()[1]:line.split()[0] for line in remote.splitlines()}
    tip = refs[head]
    if "refs/tags/"+tag in refs:
        require(refs["refs/tags/"+tag]==commit,"标签冲突")
        git("merge-base","--is-ancestor",commit,tip)
        history = git("show",tip+":"+LOG)
        require(f"## {tag}\n\n"+data["body"] in history,"日志不符或版本已放弃")
        return
    # 极少数服务端拒绝标签却已写入分支。仅对同一已核验提交补标签。
    if not published and tip==commit:
        git("push","--atomic","origin",commit+":refs/tags/"+tag)
        return
    require(not published and tip==base, "远端基准变化或缺失标签")
    git("push","--atomic","origin",commit+":"+head,commit+":refs/tags/"+tag)


def deliver(data, directory, record):
    """只补草稿缺件，按附件 ID 下载核验，已发布只读。"""
    tag = data["tag"]
    names = [f"Promptly-{tag}-windows-x64.zip",SUM]
    notes = data["body"]+"\n\n下载 Windows x64 ZIP，解压后运行 Promptly.exe。未签名，需 WebView2。请用 SHA256SUMS.txt 核验压缩包。"
    if not record:
        gh("release","create",tag,"--draft","--verify-tag","--title",tag,"--notes",notes)
    def read():
        item = releases()[tag]
        require(item["body"].replace("\r\n","\n").strip()==notes.strip() and not item["prerelease"],"发布说明冲突")
        require(all(a["name"] in names and a["state"]=="uploaded" for a in item["assets"]),"附件异常")
        return item
    item = read()
    for name in names:
        if name not in [a["name"] for a in item["assets"]]:
            require(item["draft"],"正式版本缺件")
            gh("release","upload",tag,str(directory/name))
    def check():
        current = read()
        require(sorted(a["name"] for a in current["assets"])==sorted(names),"附件缺失")
        with tempfile.TemporaryDirectory() as tmp:
            gh("release","download",tag,"--dir",tmp)
            for name in names:
                require(digest(Path(tmp,name))==data["hashes"][name],"线上附件摘要不符")
        return current
    if check()["draft"]:
        gh("release","edit",tag,"--draft=false")
    result = check()
    require(not result["draft"],"仍处于草稿状态")
    print(result["html_url"])


def publish():
    """只接受来自默认分支、指定工作流的产物，手动晋升还需核对验收摘要。"""
    data = json.loads((OUT/"manifest.json").read_bytes())
    run = os.environ["SOURCE_RUN"]
    branch = os.environ["DEFAULT_BRANCH"]
    require(run.isdecimal() and data["run"]==run and data["repo"]==REPO,"来源错误")
    info = api("actions/runs/"+run)
    require(info["path"]==".github/workflows/release.yml" and info["head_branch"]==branch
            and info["head_repository"]["full_name"]==REPO and info["event"] in ("workflow_dispatch","push")
            and info["head_sha"]==data["base"] and str(info["run_attempt"])==data["attempt"],"运行来源不符")
    tag = data["tag"]
    require(re.fullmatch("v"+VERSION,tag),"标签无效")
    path = OUT/f"Promptly-{tag}-windows-x64.zip"
    require(data["hashes"]=={n:digest(OUT/n) for n in (path.name,SUM,"commit.bundle")},"候选文件损坏")
    if run != os.environ["GITHUB_RUN_ID"]:
        require(digest(path)==os.environ["ACCEPTED_SHA"],"验收摘要不符")
    else:
        require(data["previous"],"首发需先验收候选")
    verify(path,tag[1:])
    restore(data,OUT)
    records = releases()
    push(data,branch,tag in records)
    deliver(data,OUT,records.get(tag))


if __name__ == "__main__":
    require(os.environ["GITHUB_REPOSITORY"]==REPO,"仓库不符")
    if sys.argv[1]=="prepare":
        prepare(os.environ["BUMP"])
    elif sys.argv[1]=="pack":
        pack()
    elif sys.argv[1]=="publish":
        publish()
