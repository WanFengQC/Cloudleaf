"""为隔离原生回放生成绑定来源锁的资源配置。"""

from hashlib import file_digest
import json
from pathlib import Path
import sys


BASE_SHA = "03891e9e7540fca778d02fcd5c468825a9c32b96dabb8dac6de54b21b72f1431"
UNIHAN_SHA = "1b13b199440c0ca9b59074de9100f58c6a0b847b12a7b986e1b752084ff60f8e"


def runtime_identity(path: Path, expected: str) -> dict:
    with path.open("rb") as data:
        digest = file_digest(data, "sha256").hexdigest()
    if digest != expected:
        raise ValueError(f"运行时资源 {path.name} 预期 {expected}，得到 {digest}")
    return {"path": str(path.resolve(strict=True)), "sha256": digest}


def configure(config_directory: Path, base: Path, unihan: Path) -> None:
    primary = runtime_identity(base, BASE_SHA)
    alternate = runtime_identity(unihan, UNIHAN_SHA)
    strategy = {
        "schema_version": 1,
        "revision": 2,
        "base": primary,
        "supplement": None,
        "supplement_enabled": False,
        "previous_base": None,
        "previous_supplement": None,
    }
    with (config_directory / "language-resources.json").open("x", encoding="utf-8") as handle:
        json.dump(strategy, handle, indent=2, ensure_ascii=False)
        handle.write("\n")
    print(json.dumps({"CC-CEDICT": primary["sha256"], "Unihan": alternate["sha256"]}))


if __name__ == "__main__":
    configure(*(Path(argument) for argument in sys.argv[1:]))
