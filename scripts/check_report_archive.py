"""核验工作树的轮次报告目录、历史原件身份和归档导航。"""
from argparse import ArgumentParser
from hashlib import sha256
import json
from pathlib import Path, PurePosixPath
import posixpath
import re
import subprocess
import sys
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parents[1]
REPORTS = "docs/reports"
MAPPING = f"{REPORTS}/round-39/evidence/archive-paths.json"
SHARED = {"README.md", "cloudleaf-product-readiness.md", "deferred-optimization.md"}
ROUND = re.compile(r"round-(0[1-9]|[1-9][0-9]+)\Z")
SHA = re.compile(r"[0-9a-f]{64}\Z")
OID = re.compile(r"[0-9a-f]{40}\Z")
FENCED_CODE = re.compile(r"^ {0,3}([`]{3,}|~{3,})[^\n]*\n.*?^ {0,3}\1[ \t]*(?:\n|$)", re.M | re.S)
MARKDOWN_LINK = re.compile(r"\]\(\s*(<[^>\n]+>|[^)\s]+)|^\s{0,3}\[[^\]\n]+\]:[ \t]*(<[^>\n]+>|[^\s]+)", re.M)


def run_git(root, args, **options):
    return subprocess.run(["git", *args], cwd=root, check=True, capture_output=True, **options).stdout


def digest(data):
    return sha256(data).hexdigest()


def tracked_paths(root):
    paths = run_git(root, ["ls-files", "-z", "--cached", "--others", "--exclude-standard"]).decode("utf-8")
    return {path for path in paths.split("\0") if path and (root / path).is_file()}


def canonical_path(path):
    candidate = PurePosixPath(path)
    return bool(path and not candidate.is_absolute() and not {"..", "."}.intersection(candidate.parts)
                and "\\" not in path and ":" not in path and candidate.as_posix() == path)


def read_bytes(root, name, preserve_bytes):
    data = (root / name).read_bytes()
    return data if name in preserve_bytes else data.replace(b"\r\n", b"\n")


def raw_attribute_paths(root, paths):
    request = b"".join(path.encode("utf-8") + b"\0" for path in paths)
    data = run_git(root, ["check-attr", "text", "-z", "--stdin"], input=request)
    parts = data.decode("utf-8").split("\0")[:-1]
    return {parts[i] for i in range(0, len(parts), 3) if parts[i + 2] == "unset"}


def check_file_rows(root, payload, worktree, preserve_bytes):
    errors = []
    seen_old = set()
    seen_new = set()
    for row in payload["files"]:
        old, new = row["old"], row["new"]
        part = PurePosixPath(new).parts
        if (not canonical_path(old) or not canonical_path(new) or len(part) < 4
                or "/".join(part[:2]) != REPORTS or not ROUND.fullmatch(part[2])):
            errors.append(f"归档路径不符 {old} → {new}")
            continue
        folded = new.casefold()
        if (old in seen_old or folded in seen_new or old == new or old in worktree):
            errors.append(f"归档重复或旧位置仍存在 {old} → {new}")
        seen_old.add(old)
        seen_new.add(folded)
        if not OID.fullmatch(row["oid"]) or not SHA.fullmatch(row["before"]) or not SHA.fullmatch(row["after"]):
            errors.append(f"归档身份无效 {new}")
        if new not in worktree:
            errors.append(f"迁移文件缺失 {new}")
            continue
        data = read_bytes(root, new, preserve_bytes)
        if len(data) != row["bytes"] or digest(data) != row["after"]:
            errors.append(f"迁移文件长度或 SHA-256 不符 {new}")
        if row["before"] != row["after"] and not new.endswith(".md"):
            errors.append(f"历史原件发生改写 {new}")
    return errors


def check_baseline(root, payload):
    baseline = payload["baseline"]
    if not OID.fullmatch(baseline):
        return ["迁移基线不是完整提交 SHA"]
    rows = run_git(root, ["ls-tree", "-r", "-z", baseline]).split(b"\0")[:-1]
    tree = {}
    for row in rows:
        fields, name = row.decode("utf-8").split("\t", 1)
        tree[name] = fields.split()[2]
    errors = []
    known = {row["old"] for row in payload["files"]}
    untouched = {f"{REPORTS}/{name}" for name in SHARED}
    for missing in sorted({name for name in tree if name.startswith(f"{REPORTS}/")} - known - untouched):
        errors.append(f"基线报告未登记 {missing}")
    with subprocess.Popen(["git", "cat-file", "--batch"], cwd=root, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE) as process:
        for row in payload["files"]:
            old, oid = row["old"], row["oid"]
            if tree.get(old) != oid:
                errors.append(f"基线 Git 对象不符 {old}")
                continue
            process.stdin.write(f"{oid}\n".encode("ascii"))
            process.stdin.flush()
            fields = process.stdout.readline().decode("ascii").split()
            if fields[:2] != [oid, "blob"]:
                raise ValueError(f"无法读取基线对象 {old}")
            size = int(fields[2])
            old_data = process.stdout.read(size)
            if len(old_data) != size or process.stdout.read(1) != b"\n":
                raise ValueError(f"基线对象读取不完整 {old}")
            if digest(old_data) != row["before"]:
                errors.append(f"基线 SHA-256 不符 {old}")
        process.stdin.close()
        if process.wait() != 0:
            raise ValueError("历史 Git 对象核对失败")
    return errors


def link_errors(root, worktree, names, skipped):
    folders = {parent.as_posix() for path in worktree for parent in PurePosixPath(path).parents}
    errors = []
    for name in sorted(names):
        if name not in worktree:
            continue
        data = (root / name).read_text(encoding="utf-8")
        for match in MARKDOWN_LINK.finditer(FENCED_CODE.sub("", data)):
            target = (match[1] or match[2]).strip("<>")
            if target.startswith(("/", "#")):
                continue
            url = urlsplit(target)
            if not url.path or url.scheme or url.netloc:
                continue
            path = posixpath.normpath(posixpath.join(posixpath.dirname(name), unquote(url.path)))
            if path.startswith(("../", ".local/")) or "/.local/" in path:
                continue
            if path not in worktree and path not in folders and target not in skipped.get(name, []):
                errors.append(f"归档链接失效 {name} → {target}")
    return errors


def check_archive(root, verify_baseline):
    payload = json.loads((root / MAPPING).read_text(encoding="utf-8"))
    if payload.get("schema") != 1 or not payload.get("files"):
        raise ValueError("归档清单格式无效")
    worktree = tracked_paths(root)
    current = {name for name in worktree if name.startswith(f"{REPORTS}/")}
    loose = {name for name in current if name.split("/", 2)[2] not in SHARED
             and not ROUND.fullmatch(name.split("/")[2])}
    errors = [f"未按轮次归档 {name}" for name in sorted(loose)]
    folders = {"/".join(name.split("/")[:3]) for name in current if ROUND.fullmatch(name.split("/")[2])}
    for folder in sorted(folders):
        if f"{folder}/README.md" not in current:
            errors.append(f"轮次入口缺失 {folder}")
    preserve_bytes = raw_attribute_paths(root, (row["new"] for row in payload["files"]))
    errors += check_file_rows(root, payload, worktree, preserve_bytes)
    if verify_baseline:
        errors += check_baseline(root, payload)
    names = {f"{folder}/README.md" for folder in folders}
    names |= {f"{REPORTS}/README.md", "README.md", "docs/roadmap.md", "docs/product-scope.md",
              f"{REPORTS}/cloudleaf-product-readiness.md"}
    names |= {row["new"] for row in payload["files"] if row["before"] != row["after"]}
    skips = payload.get("preexisting_unresolved_links", {})
    errors += link_errors(root, worktree, names, skips)
    return errors, len(payload["files"]), len(folders)


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--check-baseline", action="store_true", help="同时从基线提交重取历史文件")
    args = parser.parse_args()
    try:
        errors, files, folders = check_archive(ROOT, args.check_baseline)
    except (OSError, KeyError, ValueError, subprocess.CalledProcessError) as error:
        print(error, file=sys.stderr)
        return 1
    for error in errors:
        print(error, file=sys.stderr)
    print(json.dumps({"historical_source_files": files, "round_directories": folders,
                      "baseline_rehydrated": args.check_baseline, "errors": len(errors)}, ensure_ascii=False))
    return int(bool(errors))


if __name__ == "__main__":
    raise SystemExit(main())
