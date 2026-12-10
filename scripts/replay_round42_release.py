"""以实际发行 ZIP 在隔离目录验证全新安装和同平台升级。"""

import argparse
import json
from pathlib import Path
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from tools import release_archive as archive, release_stage as stage
from tools.data_pipeline.pipeline import rollback


def expect_rejected(action):
    try:
        action()
    except (OSError, ValueError):
        return
    raise AssertionError("错误工件或目标目录被接受")


def replay(root, platform, old, new, foreign):
    host, migrated = (root / name for name in ("host", "migrated"))
    stage.initialize(host)
    stage.initialize(migrated)
    baseline = stage.verify(old)
    assert baseline["platform"] == platform
    before = sorted(host.rglob("*"))
    clean = stage.preflight(host, new)
    assert clean["operation"] == "install" and sorted(host.rglob("*")) == before
    assert clean["product"]["dictionary"] == "bundled-approved"
    assert clean["product"]["broker_present"] and clean["product"]["worker_present"]
    independent = stage.install(host, new)
    assert stage.status(host)["current"] == independent["current"]
    stage.uninstall(host)

    previous = stage.install(host, old)
    settings = host / "user/input-settings.json"
    settings.parent.mkdir()
    settings.write_text('{"isolated":true}', encoding="utf-8")
    dictionary = host / "user/user-dictionary/generation-00000000000000000001.clu"
    dictionary.parent.mkdir()
    dictionary.write_bytes(b"Cloudleaf isolated migration sentinel")
    assert stage.preflight(host, new)["operation"] == "upgrade"
    expect_rejected(lambda: stage.preflight(host, foreign))
    expect_rejected(lambda: stage.install(host, foreign))
    expect_rejected(lambda: stage.preflight(host, host))
    target_name = next(component for component in clean["components"]["bin"]
                       if component.endswith(("cloudleaf_windows_ime.dll", "cloudleaf-fcitx5.so", "/Cloudleaf")))
    target = new / target_name
    binary = target.read_bytes()
    target.write_bytes(b"corrupt proposal")
    expect_rejected(lambda: stage.preflight(host, new))
    assert stage.status(host)["current"] == previous["current"]
    target.write_bytes(binary)
    upgraded = stage.install(host, new)
    package = stage.managed(host) / "releases" / upgraded["current"]["release"]
    (package / target_name).write_bytes(b"corrupt after upgrade")
    expect_rejected(lambda: stage.status(host))
    restored = rollback(stage.managed(host), verifier=stage.verify)
    assert restored["current"] == previous["current"]
    assert stage.uninstall(host) == stage.uninstall(host) == {"active": False}
    assert not stage.status(host)["active"]
    migration = stage.migrate_user(host, migrated)
    assert len(migration["files"]) == 2
    for source in (settings, dictionary):
        assert (migrated / source.relative_to(host)).read_bytes() == source.read_bytes()
    expect_rejected(lambda: stage.migrate_user(host, migrated))
    return {"previous": baseline["commit"], "manifest": stage.signature_request(new),
            "fresh_install": True, "upgrade": True, "read_only_preflight": True,
            "cross_platform_rejected": True, "managed_source_rejected": True,
            "corruption_rejected": True, "rollback": True, "migration": migration,
            "uninstall": True, "dependencies": clean["dependencies"]}


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("baseline_directory", type=Path)
    cli.add_argument("platform_archive", type=Path)
    cli.add_argument("foreign_archive", type=Path)
    args = cli.parse_args()
    with tempfile.TemporaryDirectory(prefix="cloudleaf-independent-replay-") as directory:
        root = Path(directory).resolve(strict=True)
        new, foreign = root / "new", root / "foreign"
        manifest = archive.unpack(args.platform_archive, new)
        archive.unpack(args.foreign_archive, foreign)
        assert manifest["platform"] != stage.verify(foreign)["platform"]
        baseline = stage.isolated(args.baseline_directory)
        result = replay(root, manifest["platform"], baseline, new, foreign)
        result["archive_sha256"] = archive.digest(args.platform_archive)
        print(json.dumps(result, ensure_ascii=False, sort_keys=True))


if __name__ == "__main__":
    main()
