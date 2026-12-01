"""构建固定开发读音证据，输出独立且有界的读音组合。"""

from __future__ import annotations

from collections import Counter, defaultdict
from dataclasses import dataclass
from pathlib import Path
import json

from tools.data_pipeline.pipeline import canonical, digest, load_lock, verify_release
from tools.data_pipeline.source_review import build_matrix

SCHEMA = "cloudleaf-local-reading-evidence-v1"
MAX_HYPOTHESES = 8
MAX_TEXT = 24
MAX_KEYS = 64
ORIGINAL = "cedict-original"
RELATED = "cedict-explicit-pair"
CHARACTER = "unihan-kMandarin"
MODES = (ORIGINAL, RELATED, CHARACTER)
EXPECTED_STATUSES = {
    "dictionary_unique": 27,
    "ambiguous_within_limit": 221,
    "unmappable": 229,
    "ambiguous_over_limit": 3,
}
FROZEN = {
    "development.json": (367_308, "22b0ab7c9f1da1a8527f3d1c585b51fc717709bb0b2ae4b75099aa5561f4543c"),
    "cases.tsv": (28_484, "368e1eb56cb9339cfb9808c430aaeef0423764ef1c032053577864e9c8e46621"),
    "preflight.json": (None, "f52e76334498967b2a78a444c6c4e014d64f0dbd85111ef07971121add4d89b2"),
    "challenge": (None, "6e8fd1ddcd490b04113eb38a8d55b577fcf6be89d8d09f86211ed734490a4bbc"),
    "corpus_policy": (None, "8bf055056057c74a4b4872b0f813c638890a7a9aa309aab24116f8e7564fe83a"),
}
RELEASES = {
    "cedict": {
        "lock": "cccedict-20260604-mirror7019e1c.json",
        "entries": 123_544,
        "runtime.tsv": "03891e9e7540fca778d02fcd5c468825a9c32b96dabb8dac6de54b21b72f1431",
        "records.jsonl": "168f4579a7d72c87c41a9b2bde0d5f65f1537c65b64e107ea60bbf409f7fd072",
    },
    "unihan": {
        "lock": "unihan-17.0.0.json",
        "entries": 44_431,
        "runtime.tsv": "1b13b199440c0ca9b59074de9100f58c6a0b847b12a7b986e1b752084ff60f8e",
        "records.jsonl": "09da11e46848465c358ecaecaa3758de5f4ae4ea0dd3a4a78255b78ba271de08",
    },
}
FORMAL = {"top1": None, "top5": None, "mrr": None}


@dataclass(frozen=True, order=True, slots=True)
class ReadingClaim:
    priority: int
    source: str
    source_record_id: str
    entry_id: str
    source_glyphs: str
    syllables: tuple[str, ...]


@dataclass(frozen=True, slots=True)
class ReadingEdge:
    start: int
    end: int
    glyphs: str
    syllables: tuple[str, ...]
    evidence: tuple[ReadingClaim, ...]

    def sort_key(self):
        return (self.evidence[0].priority, self.start, self.end, self.evidence[0].entry_id)


@dataclass(frozen=True, slots=True)
class Hypothesis:
    cost: tuple[int, int, int, int]
    syllables: tuple[str, ...]
    edges: tuple[ReadingEdge, ...]

    def order(self):
        return self.cost, self.syllables, tuple(edge.sort_key() for edge in self.edges)

    def prepend(self, edge):
        width = edge.end - edge.start
        priority = edge.evidence[0].priority
        units = (int(width == 1), int(priority == 2), width if priority == 1 else 0, 1)
        return Hypothesis(
            tuple(a + b for a, b in zip(self.cost, units, strict=True)),
            edge.syllables + self.syllables,
            (edge, *self.edges),
        )


def jsonl_rows(path):
    with path.open(encoding="utf-8") as stream:
        for line in stream:
            yield json.loads(line)


def claim_from(record, priority):
    return ReadingClaim(
        priority, record["source"], record["source_record_id"], record["id"],
        record["text"], tuple(record["pinyin"]),
    )


def reading_index(needed, cedict, unihan):
    index = defaultdict(lambda: defaultdict(set))
    for record in cedict:
        text = record["text"]
        if text in needed:
            original = claim_from(record, 0)
            index[text][original.syllables].add(original)
        # 只从同一记录使用明确字形关系，别名不可传递。
        for glyphs in sorted({record["traditional"], record["simplified"]} - {text}):
            if glyphs in needed and len(glyphs) == len(text):
                alias = claim_from(record, 1)
                index[glyphs][alias.syllables].add(alias)
    for record in unihan:
        text = record["text"]
        if text in needed and len(text) == 1:
            character = claim_from(record, 2)
            index[text][character.syllables].add(character)
    return {
        glyphs: {reading: tuple(sorted(claims)) for reading, claims in sorted(readings.items())}
        for glyphs, readings in sorted(index.items())
    }


def source_spans(text, index):
    graph = [[] for _ in text]
    disagreements = []
    for start in range(len(text)):
        for end in range(start + 1, len(text) + 1):
            glyphs = text[start:end]
            readings = index.get(glyphs)
            if not readings:
                continue
            by_source = defaultdict(set)
            for reading, evidence in readings.items():
                graph[start].append(ReadingEdge(start, end, glyphs, reading, evidence))
                for claim in evidence:
                    by_source[(claim.source, MODES[claim.priority])].add(reading)
            if len({frozenset(values) for values in by_source.values()}) > 1:
                disagreements.append({
                    "span": [start, end],
                    "glyphs": glyphs,
                    "observed": [
                        {"source": source, "kind": mode, "syllables": sorted(values)}
                        for (source, mode), values in sorted(by_source.items())
                    ],
                })
    return graph, disagreements


def reading_paths(graph):
    # 同一出边扩展时，后缀排序保持不变，音节前缀拼接保持后缀的不同序列。
    # K+1 个不同序列足以知道第 K 个之后还有可证实候选。
    suffix = [()] * len(graph) + [(Hypothesis((0, 0, 0, 0), (), ()),)]
    minimum = [None] * len(graph) + [0]
    for start in range(len(graph) - 1, -1, -1):
        choices = {}
        for edge in graph[start]:
            if minimum[edge.end] is None:
                continue
            bytes_to_end = sum(map(len, edge.syllables)) + minimum[edge.end]
            if minimum[start] is None or bytes_to_end < minimum[start]:
                minimum[start] = bytes_to_end
            for tail in suffix[edge.end]:
                path = tail.prepend(edge)
                order = path.order()
                previous = choices.get(path.syllables)
                if previous is not None:
                    if order < previous[0]:
                        choices[path.syllables] = (order, path)
                elif len(choices) < MAX_HYPOTHESES + 1:
                    choices[path.syllables] = (order, path)
                else:
                    worst = max(choices, key=lambda syllables: choices[syllables][0])
                    if order < choices[worst][0]:
                        del choices[worst]
                        choices[path.syllables] = (order, path)
        suffix[start] = tuple(path for _, path in sorted(choices.values(), key=lambda candidate: candidate[0]))
    return suffix[0], minimum[0]


def serialized_path(path):
    # 证据位置使用原文 Unicode 标量偏移，不能当作键序字节偏移。
    keys = sum(map(len, path.syllables))
    return {
        "syllables": path.syllables, "keyboard_bytes": keys, "within_keyboard_limit": keys <= MAX_KEYS,
        "cost": path.cost, "segments": [
            {
                "span": [edge.start, edge.end], "glyphs": edge.glyphs, "syllables": edge.syllables,
                "primary_kind": MODES[edge.evidence[0].priority],
                "claims": [
                    {"source": claim.source, "source_record_id": claim.source_record_id,
                     "entry_id": claim.entry_id, "source_glyphs": claim.source_glyphs,
                     "kind": MODES[claim.priority]}
                    for claim in edge.evidence
                ],
            } for edge in path.edges
        ],
    }


def per_case(task, index):
    text = task["text"]
    graph, disagreements = source_spans(text, index)
    paths, minimum = reading_paths(graph)
    hypotheses = [serialized_path(path) for path in paths[:MAX_HYPOTHESES]]
    review_reasons = []
    if not paths:
        review_reasons.append("no-complete-reading")
    elif len(paths) > 1:
        review_reasons.append("multiple-syllable-sequences")
    if disagreements:
        review_reasons.append("source-reading-set-difference")
    if minimum is not None and minimum > MAX_KEYS:
        review_reasons.append("all-readings-over-keyboard-limit")
    if len(paths) > MAX_HYPOTHESES:
        review_reasons.append("additional-sequences-beyond-retention")
    if hypotheses and any(segment["primary_kind"] != ORIGINAL for segment in hypotheses[0]["segments"]):
        review_reasons.append("preferred-path-uses-supplemental-evidence")

    identity = {
        "id": task["id"], "text_sha256": task["text_sha256"], "source_family": task["source_family"],
        "source_id": task["source_id"], "source_revision": task["source_revision"],
        "source_url": task["source_url"], "text_license": task["license"], "original_status": task["status"],
        "disposition": "local-development-evidence", "confirmed_human_intent": None, "formal_gold": False,
    }
    data = identity | {
        "original_text": text, "hypotheses": hypotheses, "hypotheses_truncated": len(paths) > MAX_HYPOTHESES,
        "minimum_keyboard_bytes": minimum, "any_reading_within_keyboard_limit": minimum is not None and minimum <= MAX_KEYS,
        "reading_ambiguous": len(paths) > 1, "source_set_disagreements": disagreements,
        "without_singleton_evidence_positions": [start for start, ch in enumerate(text) if ch not in index],
    }
    queue = identity | {
        "review_state": "pending", "requested": [
            "确认语境中的词义和词级读音", "核对明确字形关系与多音", "由独立作者确认真实输入意图",
        ],
        "reasons": review_reasons, "hypotheses_retained": len(hypotheses), "review_notes": None,
    }
    return data, queue


def read_frozen(path, lock_name):
    size, fingerprint = FROZEN[lock_name]
    content = path.read_bytes()
    if (size is not None and len(content) != size) or digest(content) != fingerprint:
        raise ValueError(f"固定开发材料身份不符 {lock_name}")
    return content


def release_inputs(root, release, source_name, source_matrix):
    expected = RELEASES[source_name]
    source_lock = root / "data/sources/locks" / expected["lock"]
    lock = load_lock(source_lock)
    source_report = source_matrix[lock["source_id"]]
    manifest = verify_release(release)
    if (not source_report["license_text_verified"] or not source_report["approved_scope"]
            or manifest["source"] != lock or manifest["entry_count"] != expected["entries"]
            or any(manifest["resources"][name]["sha256"] != expected[name]
                   for name in ("runtime.tsv", "records.jsonl"))):
        raise ValueError(f"固定研究词典身份或许可不符 {source_name}")
    return {
        "input_identity": {name: manifest["resources"][name]
                           for name in ("runtime.tsv", "records.jsonl", "LICENSE.txt", "source-lock.json")},
        "source_review": {key: source_report[key] for key in (
            "id", "version", "official_source_or_distributor", "license_id", "license_text_file", "license_text_sha256",
            "attribution", "approved_scope", "original_sha256", "original_bytes", "source_lock", "source_lock_sha256",
            "project_review_status", "page_or_content_exceptions", "permissions",
        )},
    }


def assessment_boundary(preflight, policy):
    source = policy["sources"]["tatoeba-cmn-r16"]
    frozen_development = {
        "original_records": preflight["development_slots"], "original_statuses": preflight["development_status"],
        "dev_fragments": preflight["dev_fragments"], "sha256": preflight["development_sha256"],
        "source_family": source["source_family"], "purpose": "frozen-local-development",
    }
    model_development = {
        "same_source_family_as_frozen": preflight["global_source_family_overlap"],
        "purpose": source["permitted_scope"], "source_family": source["source_family"],
        "train_fragments": source["train_fragments"], "nontrain_hashes": source["nontrain_hashes"],
    }
    return {
        "model_development": model_development, "frozen_development": frozen_development,
        "independent_development_and_holdout": {
            "state": "blocked", "source_families": [], "protected_hashes": None, "read_originals": False,
            "requirements": ["独立授权来源和冻结评测协议", "全局来源家族、来源单元及近重复隔离", "不参与模型调整的真实保管者"],
        },
        "formal_human_gold": {
            "state": "blocked", "inputs": None, "admission_workflow": "tools.data_pipeline.annotation_workflow",
            "requirements": ["真实输入意图、拼音与可接受输出", "作者授权、两名独立审核、分歧仲裁", "独立封存与统计门禁"],
        },
        "reading_package_eligible_for_training_holdout_or_gold": False,
        "formal_metrics": FORMAL,
    }


def build_package(root, frozen, challenge, cedict, unihan, output):
    if output.exists():
        raise ValueError("禁止覆盖既有读音构建产物")
    raw = {name: read_frozen(frozen / name, name) for name in ("development.json", "cases.tsv", "preflight.json")}
    raw["challenge"] = read_frozen(challenge, "challenge")
    raw["corpus_policy"] = read_frozen(root / "config/language/round23-research-corpora.json", "corpus_policy")
    tasks = json.loads(raw["development.json"])
    statuses = Counter(task["status"] for task in tasks)
    if (statuses != EXPECTED_STATUSES or len({task["id"] for task in tasks}) != len(tasks)
            or any(len(task["text"]) > MAX_TEXT or task["formal_gold"] or task["human_intent"] is not None
                   or digest(task["text"].encode("utf-8")) != task["text_sha256"] for task in tasks)):
        raise ValueError("冻结分母或原始正文身份不符")
    boundary = assessment_boundary(json.loads(raw["preflight.json"]), json.loads(raw["corpus_policy"]))
    review = build_matrix(root)
    sources = {record["id"]: record for record in review["sources"]}
    dictionaries = {name: release_inputs(root, release, name, sources)
                    for name, release in (("cedict", cedict), ("unihan", unihan))}
    missing = [task for task in tasks if task["status"] == "unmappable"]
    needed = {text[start:end] for task in missing for text in (task["text"],)
              for start in range(len(text)) for end in range(start + 1, len(text) + 1)}
    index = reading_index(needed, jsonl_rows(cedict / "records.jsonl"), jsonl_rows(unihan / "records.jsonl"))
    evidence, queue = zip(*(per_case(task, index) for task in missing), strict=True)
    output.mkdir(parents=True)
    payloads = {
        "reading-evidence.jsonl": b"".join(map(canonical, evidence)),
        "review-queue.jsonl": b"".join(map(canonical, queue)),
        "evaluation-boundary.json": canonical(boundary),
    }
    frequency_sources = {item["id"]: {key: item[key] for key in (
        "project_review_status", "version", "official_source_or_distributor", "approved_scope", "original_sha256",
        "original_bytes", "license_id", "permissions", "statistics_ready",
    )} for item in review["sources"] if item["id"] in (
        "subtlex-ch", "wordfreq-zh", "google-books-ngrams-zh2019", "leipzig-frequency",
    ) or item["id"].startswith("wikipedia:")}
    manifest = {
        "schema_version": 1, "format": SCHEMA, "usage": "research_only", "production_approved": False,
        "distribution_approved": False, "tool_sha256": digest(Path(__file__).read_bytes()),
        "limits": {"retained_hypotheses_per_case": MAX_HYPOTHESES, "text_unicode_scalars": MAX_TEXT,
                   "keyboard_bytes": MAX_KEYS},
        "ranking_order": ["single_character_segments", "unihan_segments", "cedict_paired_glyphs",
                          "segments", "syllables", "stable_provenance"],
        "combination_policy": "保留有界不同音节序列，重用前缀同一出边的后缀次序。不同分词但同一读音取优并保存相同区间支持来源。",
        "conflict_policy": "资料覆盖或读音集合不同单列。差异可能是多音或来源覆盖，不由程序认定对错。",
        "original_status_counts": statuses, "cases": len(evidence), "pending_review": len(queue),
        "diagnostics": {
            "evidence_complete": sum(row["minimum_keyboard_bytes"] is not None for row in evidence),
            "has_within_keyboard_limit": sum(row["any_reading_within_keyboard_limit"] for row in evidence),
            "reading_ambiguous": sum(row["reading_ambiguous"] for row in evidence),
            "retention_limit": sum(row["hypotheses_truncated"] for row in evidence),
            "case_with_source_set_difference": sum(bool(row["source_set_disagreements"]) for row in evidence),
            "sources_within_preferred_paths": Counter(segment["primary_kind"] for row in evidence
                if row["hypotheses"] for segment in row["hypotheses"][0]["segments"]),
            "review_reasons": Counter(reason for item in queue for reason in item["reasons"]),
        },
        "reading_sources": dictionaries,
        "frozen_inputs": {name: {"bytes": len(content), "sha256": digest(content)} for name, content in raw.items()},
        "sources_review_sha256": review["evidence_files_sha256"]["data/sources/source-review.jsonl"],
        "frequency_sources": frequency_sources, "modern_frequency": "unknown",
        "token_frequency": None, "document_frequency": None, "zipf": None, "formal_metrics": FORMAL,
        "outputs": {name: {"bytes": len(data), "sha256": digest(data)} for name, data in payloads.items()},
    }
    for name, data in payloads.items():
        (output / name).write_bytes(data)
    (output / "manifest.json").write_bytes(canonical(manifest))
    return manifest
