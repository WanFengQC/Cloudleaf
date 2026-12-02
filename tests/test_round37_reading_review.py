from hashlib import sha256
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from scripts.manage_round37_readings import audit, canonical, identity, prepare, read_json, source_digest


class ReadingReviewTests(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.evidence = root / 'source'
        self.evidence.mkdir()
        text_sha256 = sha256('字'.encode()).hexdigest()
        row = {'id': 'one', 'source_id': 'origin', 'text_sha256': text_sha256, 'original_text': '字',
               'hypotheses': [{'syllables': ['zi'], 'keyboard_bytes': 2, 'within_keyboard_limit': True}]}
        queue = {'id': 'one', 'source_id': 'origin', 'text_sha256': text_sha256, 'reasons': []}
        for name, obj in [('reading-evidence.jsonl', row), ('review-queue.jsonl', queue),
                          ('evaluation-boundary.json', {})]:
            (self.evidence / name).write_bytes(canonical(obj))
        files = {p.name: identity(p) for p in self.evidence.iterdir()}
        (self.evidence / 'manifest.json').write_bytes(canonical({
            'format': 'cloudleaf-local-reading-evidence-v1', 'usage': 'research_only',
            'production_approved': False, 'cases': 1, 'outputs': files,
            'limits': {'keyboard_bytes': 64}, 'reading_sources': {'origin': 'unit fixture'}}))
        self.output = root / 'packet'
        prepare(self.evidence, self.output)
        self.packet = self.output / 'packet.json'
        self.forms = [self.output / (name + '.json') for name in ('review-a', 'review-b', 'arbitration')]

    def decide(self, slot, person, action='select'):
        form = read_json(self.forms[slot])
        form.update(person_id=person, authorization_sha256='a' * 64)
        form['decisions']['one'] = {'action': action, 'hypothesis_index': 0 if action == 'select' else None,
                                    'reason': '单元测试', 'reviewed_at': '2026-12-02T12:00:00+08:00',
                                    'evidence_sha256': source_digest(read_json(self.packet)['tasks']['one'])}
        self.forms[slot].write_bytes(canonical(form))

    def test_conflict_requires_independent_arbiter_and_stays_research_only(self):
        self.assertEqual(audit(self.packet, *self.forms)['counts'], {'pending': 1})
        self.decide(0, 'fixture-a')
        self.decide(1, 'fixture-b', 'reject')
        self.assertEqual(audit(self.packet, *self.forms)['counts'], {'needs-arbitration': 1})
        self.decide(2, 'fixture-a')
        with self.assertRaisesRegex(ValueError, '独立'):
            audit(self.packet, *self.forms)
        self.decide(2, 'fixture-arbitration')
        result = audit(self.packet, *self.forms)
        self.assertEqual(result['counts'], {'selected': 1})
        self.assertFalse(result['formal_gold'])
        self.assertIsNone(result['formal_metrics']['top1'])

    def test_mutated_review_evidence_and_mutated_source_are_rejected(self):
        self.decide(0, 'fixture-a')
        form = read_json(self.forms[0])
        form['decisions']['one']['evidence_sha256'] = 'b' * 64
        self.forms[0].write_bytes(canonical(form))
        with self.assertRaisesRegex(ValueError, '不匹配'):
            audit(self.packet, *self.forms)
        (self.evidence / 'reading-evidence.jsonl').write_bytes(b'\n')
        with self.assertRaisesRegex(ValueError, 'SHA'):
            prepare(self.evidence, self.output.with_name('invalid'))
