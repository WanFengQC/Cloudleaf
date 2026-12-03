from pathlib import Path
import tempfile
import unittest

from scripts.check_report_archive import check_file_rows, digest, link_errors


class HistoricalArchiveTests(unittest.TestCase):
    def test_unstaged_duplicate_and_raw_line_ending_drift_are_rejected(self):
        old = "docs/reports/input-round14-evidence/trace.txt"
        new = "docs/reports/round-14/input-round14-evidence/trace.txt"
        data = b"command\r\n"
        row = {"old": old, "new": new, "oid": "0" * 40, "before": digest(data),
               "after": digest(data), "bytes": len(data)}
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            target = root / new
            target.parent.mkdir(parents=True)
            target.write_bytes(data)
            self.assertEqual(check_file_rows(root, {"files": [row]}, {new}, {new}), [])
            self.assertTrue(check_file_rows(root, {"files": [row, row]}, {new}, {new}))
            self.assertTrue(check_file_rows(root, {"files": [row]}, {new, old}, {new}))
            target.write_bytes(b"command\n")
            self.assertTrue(check_file_rows(root, {"files": [row]}, {new}, {new}))

    def test_preserved_historical_unresolved_link_does_not_hide_new_broken_link(self):
        page = "docs/reports/round-14/README.md"
        target = "docs/reports/round-15/input-round15-status.md"
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / page).parent.mkdir(parents=True)
            (root / page).write_text(
                "# 归档\n\n[后续](../round-15/input-round15-status.md)\n"
                "[历史](historic.md)\n[损坏](broken.md)\n", encoding="utf-8")
            (root / target).parent.mkdir(parents=True)
            (root / target).touch()
            errors = link_errors(root, {page, target}, {page}, {page: ["historic.md"]})
            self.assertEqual(len(errors), 1)
            self.assertIn("broken.md", errors[0])


if __name__ == "__main__":
    unittest.main()
