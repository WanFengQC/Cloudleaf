"""从同一 SDK 构建的组件制作并验证可独立下载的隔离工件。"""

import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import shutil
import stat
import tempfile
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

from tools import release_platforms as platforms, release_stage as stage


ROOT = Path(__file__).resolve().parents[1]
CAP = 150 * 1024 * 1024
BASE = "resources/dictionary/runtime.tsv"
PANEL = "cloudleaf-translation-panel"
WORKER = "cloudleaf-translation-worker"
GUI = "cloudleaf-settings-ui"
MAC = "Cloudleaf.app/Contents/"
LINUX = {
    "cloudleaf-fcitx5.so": "bin/cloudleaf-fcitx5.so",
    PANEL: f"bin/{PANEL}", WORKER: f"bin/{WORKER}", GUI: f"bin/{GUI}",
    "cloudleaf-clipboard-owner": "bin/cloudleaf-clipboard-owner",
    "addon/cloudleaf.conf": "resources/fcitx5/addon/cloudleaf.conf",
    "inputmethod/cloudleaf.conf": "resources/fcitx5/inputmethod/cloudleaf.conf",
    "COPYRIGHT-Fcitx5": "licenses/COPYRIGHT-Fcitx5",
    "COPYRIGHT-Wayland-Protocols": "licenses/COPYRIGHT-Wayland-Protocols",
    "COPYRIGHT-Wlr-Protocols": "licenses/COPYRIGHT-Wlr-Protocols",
}
COMPONENTS = {
    platforms.WINDOWS: {name.removeprefix("bin/"): name for name in platforms.WINDOWS_BINARIES},
    platforms.LINUX: LINUX,
    platforms.MACOS: {name: f"bin/{name}" for name in (
        MAC + "Info.plist", *(MAC + "MacOS/" + name for name in ("Cloudleaf", PANEL, WORKER, GUI))
    )},
}


def copy(root, source, relative):
    target = root / relative
    target.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, target)
    if relative.startswith("bin/") and not relative.endswith(".plist"):
        target.chmod(0o755)


def assemble(release, platform, components, base, version, commit):
    for source, target in COMPONENTS[platform].items():
        copy(release, components / source, target)
    for name in ("LICENSE", "THIRD_PARTY_NOTICES.md"):
        copy(release, ROOT / name, "licenses/" + name)
    copy(release, ROOT / "Cargo.lock", "provenance/Cargo.lock")
    copy(release, stage.DICTIONARY_CATALOG, "resources/config/language-resources.json")
    catalog = json.loads(stage.DICTIONARY_CATALOG.read_bytes())
    for entry in catalog["resources"]:
        copy(release, ROOT / entry["source_lock"], "resources/" + entry["source_lock"])
        license_name = entry["license_id"] + ".txt"
        copy(release, ROOT / "data/licenses" / license_name, "licenses/data/" + license_name)
    for name in ("opus-source-lock.json", "opus-converted-lock.json"):
        copy(release, ROOT / "config/offline-models" / name, "resources/config/offline-models/" + name)
    copy(release, base / "runtime.tsv", BASE)
    notice = base / "NOTICE.txt"
    copy(release, notice, "resources/dictionary/NOTICE.txt")
    changes, = (line for line in notice.read_bytes().splitlines() if line.startswith(b"Changes: "))
    (release / "resources/dictionary/MODIFICATIONS.txt").write_bytes(changes + b"\n")
    stage.stamp_dictionaries(release, BASE)
    return stage.seal(release, version, commit, platform=platform, product=True)


def unpack(archive, destination):
    destination = stage.isolated(destination)
    if destination.exists():
        raise ValueError("独立预检要求全新的解包目录")
    with ZipFile(archive) as bundle:
        items = bundle.infolist()
        names = set()
        if len(items) > 1000 or sum(row.file_size for row in items) > CAP:
            raise ValueError("ZIP 超出工件范围")
        for row in items:
            path = PurePosixPath(row.filename)
            if (path.is_absolute() or "\\" in row.filename
                    or not path.parts or path.as_posix() != row.filename or row.filename.casefold() in names
                    or any(not re.fullmatch(r"[A-Za-z0-9_-][A-Za-z0-9_.+-]*", p) or p.endswith(".")
                           for p in path.parts)
                    or path.parts[0] not in stage.ROLES | {stage.MANIFEST}
                    or row.is_dir() or stat.S_IFMT(row.external_attr >> 16) != stat.S_IFREG):
                raise ValueError("ZIP 包含不受支持的文件路径或类型")
            if (row.filename.startswith("bin/") and not row.filename.endswith(".plist")
                    and not (row.external_attr >> 16) & stat.S_IXUSR):
                raise ValueError("工件中原生可执行文件缺少权限")
            names.add(row.filename.casefold())
        destination.mkdir()
        for row in items:
            output = destination / row.filename
            output.parent.mkdir(parents=True, exist_ok=True)
            with bundle.open(row) as source, output.open("xb") as target:
                shutil.copyfileobj(source, target)
            output.chmod((row.external_attr >> 16) & 0o777)
    manifest = stage.verify(destination)
    if manifest["schema_version"] != 3:
        raise ValueError("工件不具备独立发行身份")
    return manifest


def pack(platform, components, base, output, version, commit):
    with tempfile.TemporaryDirectory(prefix="cloudleaf-build-package-") as scratch:
        # macOS 可能以 /var 软链接返回临时目录。只规范化本进程新建的目录。
        temp = Path(scratch).resolve(strict=True)
        release = temp / "release"
        manifest = assemble(release, platform, components, base, version, commit)
        archive = temp / "package.zip"
        with ZipFile(archive, "x", compression=ZIP_DEFLATED, compresslevel=6) as zip:
            for file in sorted(path for path in release.rglob("*") if path.is_file()):
                info = ZipInfo(file.relative_to(release).as_posix())
                mode = 0o755 if info.filename.startswith("bin/") and not info.filename.endswith(".plist") else 0o644
                info.create_system = 3
                info.external_attr = (stat.S_IFREG | mode) << 16
                info.compress_type = ZIP_DEFLATED
                zip.writestr(info, file.read_bytes())
        unpacked = temp / "unpacked"
        if unpack(archive, unpacked) != manifest:
            raise ValueError("独立工件解包不一致")
        output.mkdir(parents=True, exist_ok=True)
        target = output / f"cloudleaf-{version}-{platform}-{manifest['architecture']}.zip"
        with archive.open("rb") as source, target.open("xb") as destination:
            shutil.copyfileobj(source, destination)
        return {"archive": target.name, "archive_sha256": digest(target),
                "manifest": stage.signature_request(unpacked)}


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    commands = cli.add_subparsers(dest="command", required=True)
    create = commands.add_parser("pack")
    create.add_argument("platform", choices=platforms.ARCHITECTURES)
    for name in ("components", "base", "output"):
        create.add_argument(name, type=Path)
    create.add_argument("version")
    create.add_argument("commit")
    extract = commands.add_parser("unpack")
    extract.add_argument("archive", type=Path)
    extract.add_argument("destination", type=Path)
    args = cli.parse_args()
    if args.command == "pack":
        result = pack(args.platform, args.components, args.base, args.output, args.version, args.commit)
        summary = args.output / "artifact.json"
        with summary.open("x", encoding="utf-8", newline="\n") as stream:
            json.dump(result, stream, ensure_ascii=False, indent=2)
            stream.write("\n")
    else:
        result = unpack(args.archive, args.destination)
    print(json.dumps(result, ensure_ascii=False, sort_keys=True))


if __name__ == "__main__":
    main()
