"""验证独立读音证据的字形、路径、容量和用途边界。"""

from itertools import product
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))

from round36_reading_evidence import (  # noqa: E402
    CHARACTER, MAX_HYPOTHESES, ORIGINAL, RELATED, assessment_boundary, per_case, read_frozen,
    reading_index, reading_paths, source_spans,
)


def lexeme(identity, text, reading, traditional=None):
    return {"id": f"entry:{identity}", "source": "cccedict:fixed", "source_record_id": f"word:{identity}",
            "pinyin": reading, "text": text, "simplified": text, "traditional": traditional or text}


def character(identity, text, reading):
    return {"id": f"entry:{identity}", "source": "unicode:fixed", "source_record_id": f"U{ord(text):04X}:0",
            "pinyin": [reading], "text": text}


def task(text):
    return {"id": "case-1", "text": text, "text_sha256": "test", "source_family": "local-fixture",
            "source_id": "1", "source_revision": "fixed", "source_url": "example.invalid", "license": "MIT",
            "status": "unmappable"}


class Round36ReadingEvidenceTests(unittest.TestCase):
    def test_retains_original_glyphs_and_prioritizes_explicit_word_evidence(self):
        original = "重慶"
        lookup = reading_index(
            {original, "重", "慶"},
            [lexeme("word", "重庆", ["chong", "qing"], traditional=original),
             lexeme("single", "重", ["zhong"])],
            [character("one", "重", "zhong"), character("two", "慶", "qing")],
        )
        case, review = per_case(task(original), lookup)
        self.assertEqual(case["original_text"], original)
        self.assertEqual(case["original_status"], "unmappable")
        self.assertEqual([h["syllables"] for h in case["hypotheses"]],
                         [("chong", "qing"), ("zhong", "qing")])
        word = case["hypotheses"][0]["segments"][0]
        self.assertEqual((word["span"], word["glyphs"], word["primary_kind"]), ([0, 2], original, RELATED))
        self.assertEqual((word["claims"][0]["source_glyphs"], word["claims"][0]["source_record_id"]),
                         ("重庆", "word:word"))
        same = case["hypotheses"][1]["segments"][0]
        self.assertEqual([claim["kind"] for claim in same["claims"]], [ORIGINAL, CHARACTER])
        self.assertTrue(case["reading_ambiguous"])
        self.assertEqual(review["review_state"], "pending")
        self.assertIsNone(review["confirmed_human_intent"])
        self.assertFalse(review["formal_gold"])

    def test_keeps_source_disagreement_and_does_not_inherit_aliases_or_normalize(self):
        lookup = reading_index(
            {"發", "髮", "发", "崎", "﨑"},
            [lexeme("issue", "发", ["fa"], traditional="發"),
             lexeme("hair", "发", ["fei"], traditional="髮"),
             lexeme("exact", "髮", ["fa"]), lexeme("compat", "崎", ["qi"])],
            [character("c", "髮", "fei")],
        )
        self.assertEqual(set(lookup["發"]), {("fa",)})
        self.assertEqual(set(lookup["髮"]), {("fa",), ("fei",)})
        self.assertNotIn("﨑", lookup)
        evidence, queue = per_case(task("髮"), lookup)
        self.assertEqual(len(evidence["source_set_disagreements"]), 1)
        self.assertEqual({r["kind"] for r in evidence["source_set_disagreements"][0]["observed"]},
                         {ORIGINAL, RELATED, CHARACTER})
        self.assertIn("source-reading-set-difference", queue["reasons"])
        self.assertEqual(evidence["hypotheses"][0]["syllables"], ("fa",))

    def test_bounded_paths_equal_independent_small_cartesian_projection(self):
        letters = "重行"
        left = [lexeme("a", "重", ["cheng"]), lexeme("b", "重", ["chong"])]
        right = [lexeme("a2", "行", ["hang"]), lexeme("b2", "行", ["xing"])]
        index = reading_index(set(letters), left + right, [])
        graph, _ = source_spans(letters * 3, index)
        actual, shortest = reading_paths(graph)
        expected = sorted(product(*([("cheng", "chong"), ("hang", "xing")] * 3)))
        self.assertEqual([path.syllables for path in actual], expected[:MAX_HYPOTHESES + 1])
        self.assertEqual(shortest, 27)
        case, queue = per_case(task(letters * 3), index)
        self.assertTrue(case["hypotheses_truncated"])
        self.assertEqual(len(case["hypotheses"]), MAX_HYPOTHESES)
        self.assertIn("additional-sequences-beyond-retention", queue["reasons"])

    def test_shortest_path_evidence_is_independent_of_preferred_length(self):
        phrase = "啊" * 13
        lookup = reading_index(
            {phrase, "啊"}, [lexeme("phrase", phrase, ["shuang"] * 13), lexeme("short", "啊", ["a"])], [],
        )
        result, review = per_case(task(phrase), lookup)
        self.assertFalse(result["hypotheses"][0]["within_keyboard_limit"])
        self.assertTrue(result["any_reading_within_keyboard_limit"])
        self.assertEqual(result["minimum_keyboard_bytes"], 13)
        self.assertNotIn("all-readings-over-keyboard-limit", review["reasons"])

    def test_rejects_different_challenge_and_research_cannot_be_gold(self):
        with tempfile.TemporaryDirectory() as tmp:
            challenge = Path(tmp) / "altered.tsv"
            challenge.write_text("not the frozen proposal\n", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "challenge"):
                read_frozen(challenge, "challenge")
        policy = {"sources": {"tatoeba-cmn-r16": {
            "source_family": "family", "permitted_scope": "local_research_training",
            "train_fragments": {}, "nontrain_hashes": {},
        }}}
        boundary = assessment_boundary({
            "development_slots": 480, "development_status": {"unmappable": 229}, "dev_fragments": 11067,
            "development_sha256": "fixed", "global_source_family_overlap": True,
        }, policy)
        self.assertFalse(boundary["reading_package_eligible_for_training_holdout_or_gold"])
        self.assertFalse(boundary["independent_development_and_holdout"]["read_originals"])
        self.assertEqual(boundary["formal_human_gold"]["state"], "blocked")
        self.assertEqual(boundary["formal_metrics"], {"top1": None, "top5": None, "mrr": None})


if __name__ == "__main__":
    unittest.main()
