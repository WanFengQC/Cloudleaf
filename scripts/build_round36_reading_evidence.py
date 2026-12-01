"""生成仅在本地保留的 Round 36 读音证据和人工复核队列。"""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from round36_reading_evidence import build_package


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("frozen", "challenge", "cedict", "unihan", "output"):
        parser.add_argument(f"--{name}", type=Path, required=True)
    args = parser.parse_args()
    if not args.output.resolve().is_relative_to((ROOT / ".local").resolve()):
        parser.error("仅允许向本工作树下的 .local 写入原文和研究派生物")
    manifest = build_package(ROOT, args.frozen, args.challenge, args.cedict, args.unihan, args.output)
    print(json.dumps({
        "format": manifest["format"], "cases": manifest["cases"], "pending_review": manifest["pending_review"],
        "diagnostics": manifest["diagnostics"], "outputs": manifest["outputs"],
        "modern_frequency": manifest["modern_frequency"], "formal_metrics": manifest["formal_metrics"],
    }, ensure_ascii=False, sort_keys=True))


if __name__ == "__main__":
    main()
