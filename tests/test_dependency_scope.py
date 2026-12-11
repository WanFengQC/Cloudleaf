"""验证 dependency_scope 将 cloudleaf-native-core 纳入输入依赖边界审计。"""

from __future__ import annotations

import copy
import json
from pathlib import Path
import subprocess
import sys
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from scripts.dependency_scope import (
    NATIVE_CORE_ROOTS,
    select_workspace_closure,
    validate_input_dependency_boundary,
)


class DependencyScopeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        raw = subprocess.check_output(
            ["cargo", "metadata", "--locked", "--offline", "--format-version", "1"],
            cwd=ROOT,
            encoding="utf-8",
        )
        cls.metadata = json.loads(raw)

    def test_native_core_passes_input_dependency_boundary(self) -> None:
        inputs, ipc = validate_input_dependency_boundary(self.metadata)
        self.assertTrue(inputs["workspace_members"])
        self.assertEqual(len(ipc["workspace_members"]), 1)
        native = select_workspace_closure(self.metadata, NATIVE_CORE_ROOTS)
        names = {p["name"] for p in native["packages"]}
        self.assertIn("cloudleaf-native-core", names)
        self.assertNotIn("cloudleaf-offline", names)
        self.assertNotIn("cloudleaf-translation", names)

    def test_native_core_rejects_network_or_offline_dependency(self) -> None:
        mutated = copy.deepcopy(self.metadata)
        members = set(mutated["workspace_members"])
        ids = {p["name"]: p["id"] for p in mutated["packages"] if p["id"] in members}
        native_id = ids["cloudleaf-native-core"]
        offline_id = ids["cloudleaf-offline"]
        for node in mutated["resolve"]["nodes"]:
            if node["id"] == native_id:
                node["dependencies"].append(offline_id)
                break
        with self.assertRaises(AssertionError):
            validate_input_dependency_boundary(mutated)


if __name__ == "__main__":
    unittest.main()
