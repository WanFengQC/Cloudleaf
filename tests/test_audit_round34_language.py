"""Round 34 研究模型只检查固定分区、序列评分和分母。"""

from collections import Counter
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))

from audit_round34_language import (  # noqa: E402
    BOS, EOS, UNKNOWN, choose_development, fixed_rank, mapping, probability, score, train_model,
)
from build_word_context import sha  # noqa: E402


def fragment(identity, text, family):
    return {"sentence_id": str(identity), "family": family, "fragment_index": 0,
            "text": text, "sha256": sha(text.encode("utf-8"))}


class Round34LanguageTests(unittest.TestCase):
    def test_reading_distinguishes_segmentation_from_distinct_syllables(self):
        lookup = {"甲乙": [("jia", "yi")], "甲": [("jia",)], "乙": [("yi",)]}
        self.assertEqual(mapping("甲乙", lookup, [1, 2]),
                         ("dictionary_unique", ("jia", "yi")))
        lookup["乙"].append(("yi2",))
        self.assertEqual(mapping("甲乙", lookup, [1, 2]),
                         ("ambiguous_within_limit", ("jia", "yi")))
        self.assertEqual(mapping("甲乙丙", lookup, [1, 2]), ("unmappable", ()))

    def test_training_exclusions_use_original_id_family_exact_and_near(self):
        train = [fragment(1, "甲乙丙丁戊己庚辛壬癸", "cmn:1")]
        dev = [fragment(1, "山河湖海花草", "cmn:2"),
               fragment(3, "鸟兽昆虫树林", "cmn:1"),
               fragment(4, train[0]["text"], "cmn:4"),
               fragment(5, "甲乙丙丁戊己庚辛壬癸子", "cmn:5"),
               fragment(6, "日月星辰天地方圆", "cmn:6"),
               fragment(7, "春夏秋冬风雪交替", "cmn:7")]
        selected, dropped = choose_development(dev, train, [], set(), set())
        self.assertEqual({row["sentence_id"] for row, _ in selected}, {"6", "7"})
        self.assertEqual(dropped, Counter(train_family_or_id=2, train_exact_or_near=2))

    def test_training_resets_boundaries_and_unknown_has_finite_backoff(self):
        rows = [{"text": text} for text in ["甲乙", "甲乙", "甲丙", "甲丙", "乙乙"]]
        model, counts, encoding = train_model(rows)
        self.assertEqual(counts["trigram"]["events"], 15)
        self.assertEqual(model[2][BOS, BOS, "甲"], 4)
        self.assertEqual(model[2]["甲", "乙", EOS], 2)
        self.assertNotIn(("甲", "乙", "甲"), model[2])
        self.assertNotIn((BOS, "乙"), model[1])
        self.assertNotIn(UNKNOWN, model[0])
        self.assertLess(score("𠮷", model, 3), 0)
        self.assertEqual(train_model(rows)[2], encoding)

    def test_missing_trigram_context_falls_back_and_target_is_never_added(self):
        model, _, _ = train_model([{"text": "甲甲"}] * 4)
        candidates = ["乙", "𠮷"]
        self.assertEqual(probability(BOS, UNKNOWN, EOS, model, 2),
                         probability(BOS, UNKNOWN, EOS, model, 3))
        self.assertEqual(fixed_rank(candidates, "没在池里", model, 3)[0], None)
        self.assertEqual(fixed_rank(candidates, "乙", model, 3)[0], 1)

    def test_high_support_context_preserves_positive_unknown_probability(self):
        model, _, _ = train_model([{"text": "甲" * 11}] * 20_000)
        self.assertGreater(probability(BOS, BOS, UNKNOWN, model, 3), 0)
        self.assertLess(score("乙", model, 3), 0)


if __name__ == "__main__":
    unittest.main()
