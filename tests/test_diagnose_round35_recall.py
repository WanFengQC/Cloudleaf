"""固定候选日志到达性、候选数和阶段边界。"""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from diagnose_round35_recall import (
    DISPLAY, POOL_MODE, WORK_MODES, parse_archive, pool_observation, read_candidate_replay,
    RUST_INPUTS,
)


class RecallDiagnosisTests(unittest.TestCase):
    def test_keeps_exact_outside_top_k_distinct_from_unknown_or_bounded_loss(self):
        case = {"reach": {"甲": "Some(true)"}, "graph_ns": 0, "fusion": {},
                "candidates": {DISPLAY: [], "lexical10": ["甲"]}, "states": {},
                "work": {"character-exact": {"complete": True, "budget": "None"},
                         POOL_MODE: {"budget": "None", "width_pruned": 2}}}
        outcome = pool_observation(case, ["甲"])
        self.assertEqual(outcome["pool_evidence"], "outside_guaranteed_character_top50")
        self.assertEqual(outcome["display_evidence"], "removed_by_display_cutoff")
        self.assertIsNone(outcome["ranks"][DISPLAY])
        case["candidates"]["character-exact"] = ["乙", "甲"]
        outcome = pool_observation(case, ["甲"])
        self.assertEqual(outcome["pool_evidence"], "bounded_search_loss_against_complete_same_ranker")
        self.assertEqual(outcome["target_pruning_event"], "undetermined")
        case["work"]["character-exact"].update(complete=False, budget="Some(ResidentPaths)")
        self.assertEqual(pool_observation(case, ["甲"])["pool_evidence"], "undetermined")

    def test_known_traces_must_include_complete_observation(self):
        case = {"sample": ("dev", "full", "jia", "甲", "")}
        rows = ["IDENTITY\truntime\t0", "CASE\tsample\tdev\tfull\tjia\t甲\t-\t0",
                "REACH\tsample\t甲\tSome(true)", "FUSION\tsample\t0\t0\t0\t0\t0\t0\t0"]
        rows.extend(f"WORK\tsample\t{mode}\t0\tNone\ttrue\t0\t0\t0\t0\t0" for mode in WORK_MODES)
        rows.extend(f"STATE\tsample\t{mode}\t0\t0\tNone\tfalse" for mode in (POOL_MODE, "fusion-char"))
        self.assertEqual(set(parse_archive("\n".join(rows), ["runtime"], case)), set(case))
        with self.assertRaisesRegex(ValueError, "阶段证据缺失"):
            parse_archive("\n".join(rows[:-1]), ["runtime"], case)
        with self.assertRaisesRegex(ValueError, "候选数量不一致"):
            parse_archive("\n".join([*rows, "CAND\tsample\tlexical10\t1\t甲"]), ["runtime"], case)

    def test_applied_requires_an_actual_ranked_candidate(self):
        cases = {"sample": ("dev", "full", "a", "甲|乙", "")}
        header = "\t".join(("READY", *RUST_INPUTS[:3]))
        key = "KEY\tsample\tstable\t0\t10\t1\t1\t1\tNone\t0\t0"
        candidate = "CANDIDATE\tsample\tstable\t1\t乙\tbound-id\tpath"
        applied = "APPLIED\tsample\tstable\t1\t乙\t0\t0\tfalse"
        value = read_candidate_replay("\n".join((header, key, candidate, applied)), cases)
        self.assertEqual(value["sample", "stable"]["applied"]["text"], "乙")
        self.assertEqual(value["sample", "stable"]["rank"], 1)
        with self.assertRaisesRegex(ValueError, "Applied 与实际候选不符"):
            read_candidate_replay("\n".join((header, key, applied)), cases)


if __name__ == "__main__":
    unittest.main()
