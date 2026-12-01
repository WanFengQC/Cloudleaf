"""固定 Tatoeba 开发诊断和有界字符语言模型比较，不参与输入服务。"""

from __future__ import annotations

import argparse
from collections import Counter
import gzip
import heapq
import json
from pathlib import Path
import subprocess
import sys
import time
import unicodedata

from build_word_context import (
    BOS, EOS, FRAGMENT_KEYS, POLICY, ROOT, SPLIT_SALT, UNKNOWN, canonical, is_han,
    corpus_receipt, leaks, load_train, log2_fixed, overlap_index, protected_development, read_lexicon,
    read_locked, sha,
)
from freeze_word_context_validation import PREVIOUS_TASKS, ROUND24_TASKS, jsonl

SALT = "cloudleaf-round34-tatoeba-fixed-development-v1:"
BASE_RUNTIME = "03891e9e7540fca778d02fcd5c468825a9c32b96dabb8dac6de54b21b72f1431"
CAPS = (8_192, 131_072, 65_536)
COUNT_FLOOR = 2
PRIOR_WEIGHT = 8
PROBABILITY_BITS = 64
SCALE = 1 << PROBABILITY_BITS
MAX_KEYS = 64
STRATA = ((6, 9), (10, 14), (15, 24))
SLOTS_PER_STRATUM = 160
POOL_MODE = "character-distinct"
ARCHIVED_RUST = "655242dd7116e7c27834d40c019a438dd842dfa304a01d010093d7bcbeeb9c44"
ARCHIVED_IMPLEMENTATION = "12707e3036243198878cd95e33bb255631806edb"
RUST_INPUTS = (
    BASE_RUNTIME,
    "36dc4d9057bc70e3494fe397da09e8ab6f187c435bd735b66a7734f9d414fce5",
    "516d78a23786470c5ba7c1c7ee45e82c80eaaccd7eb1e3b541faf55d8f93b44b",
    "f8062a4a8e456135840b9df51857c84e3ea3f16f59ced4f9dc85a5bd19fade3a",
)
PRIOR_LOCKS = (
    PREVIOUS_TASKS, ROUND24_TASKS,
    {"bytes": 23657, "sha256": "49816416cf1b485507e08638c790f44eb3e6cdf17e3c38c7534819e27d8ea01d"},
)
CONTEXT_LOCKS = (
    {"bytes": 1604, "sha256": "a593d8c5e11f3ee795ca8d344755908d80a8e325b070c25a6a5fcc1adedae90b"},
    {"bytes": 1601, "sha256": "ff19ac7539740bbcd469bb03bcabc87e29a1369c50bd3ac71b1906e55e749bd1"},
)
ROUND33_POOL = {"bytes": 3305985,
                "sha256": "11935cb9468045324e83b81186dc579d07b10b7c1f8f46697bf1ae33f3311395"}


def save_json(path, value):
    data = (json.dumps(value, ensure_ascii=False, indent=2, sort_keys=True) + "\n").encode("utf-8")
    path.write_bytes(data)
    return sha(data)


def add_fixed_development(paths, locked, prior_ids, prior_families):
    pairs = []
    for path, lock in zip(paths, locked, strict=True):
        for row in jsonl(read_locked(path, lock)):
            prior_ids.add(row["source_id"])
            prior_families.add(row["component_family"])
            pairs.append((str(len(pairs)), row["source_text"]))
    return pairs


def choose_development(rows, train, prior, prior_ids, prior_families):
    prior_index = overlap_index(prior)
    train_index = overlap_index((str(i), row["text"]) for i, row in enumerate(train))
    train_families = {row["family"] for row in train}
    train_ids = {row["sentence_id"] for row in train}
    selected, selected_ids, selected_families = [], set(), set()
    slots, drops = Counter(), Counter()
    for row in sorted(rows, key=lambda row: sha(
            f"{SALT}{row['family']}:{row['sentence_id']}:{row['sha256']}".encode("utf-8"))):
        source, family, text = row["sentence_id"], row["family"], row["text"]
        length = next((f"{a}-{b}" for a, b in STRATA if a <= len(text) <= b), None)
        if length is None:
            drops["outside_length"] += 1
        elif slots[length] == SLOTS_PER_STRATUM:
            drops["outside_frozen_quota"] += 1
        elif family in train_families or source in train_ids:
            drops["train_family_or_id"] += 1
        elif leaks(text, train_index):
            drops["train_exact_or_near"] += 1
        elif family in prior_families or source in prior_ids or leaks(text, prior_index):
            drops["previous_development_overlap"] += 1
        elif (family in selected_families or source in selected_ids
              or leaks(text, overlap_index((str(i), item["text"])
                                           for i, (item, _) in enumerate(selected)))):
            drops["selected_development_overlap"] += 1
        else:
            selected.append((row, length))
            selected_ids.add(source)
            selected_families.add(family)
            slots[length] += 1
    return selected, drops


def mapping(text, lookup, widths):
    # 每个后缀最多保留两个不同音节序列，词条平局不足以说明读音歧义。
    paths = [{} for _ in text] + [{(): 0}]
    for start in range(len(text) - 1, -1, -1):
        choices = {}
        for width in widths:
            if start + width > len(text):
                break
            for pronunciation in lookup.get(text[start:start + width], ()):
                for tail, tokens in paths[start + width].items():
                    full = pronunciation + tail
                    choices[full] = min(tokens + 1, choices.get(full, len(text) + 1))
        paths[start] = dict(heapq.nsmallest(2, choices.items(), key=lambda item: (item[1], item[0])))
    if not paths[0]:
        return "unmappable", ()
    preferred = next(iter(paths[0]))
    over_limit = sum(map(len, preferred)) > MAX_KEYS
    if len(paths[0]) > 1:
        return ("ambiguous_over_limit" if over_limit else "ambiguous_within_limit"), preferred
    return ("over_length" if over_limit else "dictionary_unique"), preferred


def prepare_dataset(corpus, source_dir, runtime, prior_paths, context_paths):
    raw_policy = POLICY.read_bytes()
    policy = json.loads(raw_policy)
    source = policy["sources"]["tatoeba-cmn-r16"]
    if source["permitted_scope"] != "local_research_training" or source["production_approved"]:
        raise ValueError("固定训练来源用途变化")
    external = policy["sources"]["wikinews-zh-r17"]["development_tasks"]
    external_index = protected_development(jsonl(
        gzip.decompress(read_locked(ROOT / external["path"], external))))
    train_raw, nontrain_hashes, _ = corpus_receipt(source, corpus, source_dir, None)
    train, train_stats = load_train(train_raw, nontrain_hashes, external_index)
    dev_raw = read_locked(corpus / "dev-fragments.jsonl", source["dev_fragments"])
    dev = jsonl(dev_raw)
    if (len(train), len(dev), sum(len(row["text"]) for row in train)) != (84_959, 11_067, 709_544):
        raise ValueError("固定分区数量或训练字数变化")
    for row in dev:
        bucket = int(sha((SPLIT_SALT + row["family"]).encode("utf-8"))[:16], 16) % 100
        if (set(row) != FRAGMENT_KEYS or not 80 <= bucket < 90
                or sha(row["text"].encode("utf-8")) != row["sha256"]
                or not all(map(is_han, row["text"]))):
            raise ValueError("原开发分区形状或身份不符")

    historic = source["used_dev_tasks"]
    prior = jsonl(read_locked(ROOT / historic["path"], historic))
    prior_ids = {str(row["source_sentence_id"]) for row in prior}
    prior_families = {row["family"] for row in dev if row["sentence_id"] in prior_ids}
    pairs = list((str(i), text) for i, text in enumerate(sorted(external_index[0])))
    pairs.extend((f"historical-{i}", row["desired_text"]) for i, row in enumerate(prior))
    more = add_fixed_development(prior_paths, PRIOR_LOCKS, prior_ids, prior_families)
    pairs.extend((f"prior-{key}", text) for key, text in more)
    for path, lock in zip(context_paths, CONTEXT_LOCKS, strict=True):
        for line in read_locked(path, lock).decode("utf-8").splitlines()[1:]:
            identity, _, _, _, targets, _ = line.split("\t")
            pairs.extend((f"{path.name}-{identity}-{i}", target)
                         for i, target in enumerate(targets.split("|")))

    runtime_raw = read_locked(runtime, {"sha256": BASE_RUNTIME,
                                        "bytes": policy["lexicons"][BASE_RUNTIME]["bytes"]})
    read_lexicon(runtime_raw)
    lookup = {}
    for line in runtime_raw.decode("utf-8").splitlines()[2:]:
        _, pinyin, word, *_ = line.split("\t")
        lookup.setdefault(word, set()).add(tuple(pinyin.split(" ")))
    widths = sorted({len(word) for word in lookup if len(word) <= STRATA[-1][1]})
    tasks, counters = [], Counter()
    selected, exclusions = choose_development(dev, train, pairs, prior_ids, prior_families)
    for n, (row, length) in enumerate(selected, 1):
        status, syllables = mapping(row["text"], lookup, widths)
        counters[status] += 1
        tasks.append({"id": f"r34-frozen-{n:03}", "text": row["text"], "text_sha256": row["sha256"],
                      "source_id": row["sentence_id"], "fragment_index": row["fragment_index"],
                      "component_family": row["family"], "source_family": source["source_family"],
                      "source_revision": source["revision"],
                      "source_url": f'https://tatoeba.org/en/sentences/show/{row["sentence_id"]}',
                      "length_band": length, "language": "Han-only original script",
                      "status": status, "syllables": syllables, "raw": "".join(syllables),
                      "license": source["license"], "human_intent": None, "formal_gold": False})
    metadata = {"train_sha256": sha(train_raw), "dev_sha256": sha(dev_raw), "policy_sha256": sha(raw_policy),
                "vocabulary_sha256": sha(runtime_raw), "source_family": source["source_family"],
                "source_revision": source["revision"], "source_license": source["license"],
                "original_files": source["original_files"], "nontrain_hashes": source["nontrain_hashes"],
                "prior_inputs": [historic, *PRIOR_LOCKS, *CONTEXT_LOCKS, external],
                "global_source_family_overlap": True, "eligible_for_formal_evaluation": False,
                "training": train_stats, "dev_fragments": len(dev), "development_exclusions": exclusions,
                "historical_comparison_texts": len(pairs), "development_slots": len(tasks),
                "development_status": counters, "length_bands": Counter(row["length_band"] for row in tasks)}
    return train, tasks, metadata


def compact(observations, cap):
    return dict(heapq.nsmallest(cap, ((key, count) for key, count in observations.items()
                                      if count >= COUNT_FLOOR),
                               key=lambda item: (-item[1], item[0])))


def train_model(rows):
    observed = Counter(c for row in rows for c in row["text"])
    alphabet = compact(observed, CAPS[0] - 2)
    unigram, bigram, trigram = Counter(), Counter(), Counter()
    for row in rows:
        a = b = BOS
        for symbol in (*row["text"], EOS):
            c = symbol if symbol in alphabet or symbol == EOS else UNKNOWN
            unigram[c] += 1
            bigram[b, c] += 1
            trigram[a, b, c] += 1
            a, b = b, c
    kept_bigrams, kept_trigrams = compact(bigram, CAPS[1]), compact(trigram, CAPS[2])
    kept_counts = (unigram, kept_bigrams, kept_trigrams)
    counts = {}
    lines = ["# cloudleaf-round34-character-context-v1"]
    for order, (kept, full) in enumerate(zip(kept_counts, (unigram, bigram, trigram), strict=True), 1):
        name = ("unigram", "bigram", "trigram")[order - 1]
        counts[name] = {"events": sum(full.values()), "observed_rows": len(full), "stored_rows": len(kept),
                        "stored_events": sum(kept.values()), "max_rows": CAPS[order - 1]}
        for key, count in sorted(kept.items()):
            terms = (key,) if order == 1 else key
            lines.append("\t".join(map(str, (order, *terms, count))))
    bigram_context, trigram_context = Counter(), Counter()
    for (b, _), value in kept_bigrams.items():
        bigram_context[b] += value
    for (a, b, _), value in kept_trigrams.items():
        trigram_context[a, b] += value
    model = unigram, kept_bigrams, kept_trigrams, bigram_context, trigram_context, sum(unigram.values())
    return model, counts, ("\n".join(lines) + "\n").encode("utf-8")


def probability(a, b, c, model, order):
    unigram, bigram, trigram, bigram_context, trigram_context, total = model
    vocabulary = len(unigram) + (UNKNOWN not in unigram)
    p = ((unigram[c] + 1) * SCALE) // (total + vocabulary)
    if bigram_context[b]:
        p = (bigram.get((b, c), 0) * SCALE + PRIOR_WEIGHT * p) // (bigram_context[b] + PRIOR_WEIGHT)
    if order == 3 and trigram_context[a, b]:
        p = (trigram.get((a, b, c), 0) * SCALE + PRIOR_WEIGHT * p) // (trigram_context[a, b] + PRIOR_WEIGHT)
    return p


def score(text, model, order):
    a = b = BOS
    units = 0
    text = unicodedata.normalize("NFC", text)
    for symbol in (*text, EOS):
        c = symbol if symbol in model[0] or symbol == EOS else UNKNOWN
        units += log2_fixed(probability(a, b, c, model, order)) - PROBABILITY_BITS * 1024
        a, b = b, c
    return units


def fixed_rank(candidates, target, model, order):
    start = time.perf_counter_ns()
    ranked = sorted(enumerate(candidates), key=lambda item: (-score(item[1], model, order), item[0]))
    return (next((n for n, (_, text) in enumerate(ranked, 1) if text == target), None),
            time.perf_counter_ns() - start)


def run_pool(binary, inputs, fixture, output):
    actual_binary = sha(binary.read_bytes())
    if actual_binary != ARCHIVED_RUST:
        raise ValueError("历史 Rust 候选生成器身份不符")
    fixture_sha = sha(fixture.read_bytes())
    cmd = [str(binary)]
    for path, expected in zip(inputs, RUST_INPUTS, strict=True):
        cmd.extend((str(path), expected))
    cmd.extend((str(fixture), fixture_sha))
    start = time.perf_counter_ns()
    deadline = 900
    try:
        with (output / "pool.log").open("wb") as out, (output / "pool.stderr").open("wb") as err:
            result = subprocess.run(cmd, stdout=out, stderr=err, timeout=deadline, check=False)
    except subprocess.TimeoutExpired:
        result = None
    invocation = {"command": cmd, "cwd": str(Path.cwd()), "exit_code": result.returncode if result else None,
                  "elapsed_ns": time.perf_counter_ns() - start, "timeout_seconds": deadline,
                  "harness_timeout": result is None,
                  "binary_sha256": actual_binary, "rust_implementation": ARCHIVED_IMPLEMENTATION,
                  "stdout_sha256": sha((output / "pool.log").read_bytes()),
                  "stderr_sha256": sha((output / "pool.stderr").read_bytes())}
    save_json(output / "invocation.json", invocation)
    if result is None:
        raise TimeoutError("历史候选生成超时，保留原始部分结果")
    result.check_returncode()
    return fixture_sha, invocation


def read_pool(path, fixture_sha, tasks):
    expected = {row["id"]: row for row in tasks}
    recorded = {}
    with path.open(encoding="utf-8") as stream:
        if next(stream).strip().split("\t")[:6] != ["IDENTITY", *RUST_INPUTS, fixture_sha]:
            raise ValueError("候选证据的模型或开发样本身份不符")
        for line in stream:
            fields = line.rstrip("\r\n").split("\t")
            tag, identity = fields[:2]
            if tag == "CASE":
                task = expected[identity]
                if identity in recorded or fields[2:6] != [task["status"], "full", task["raw"], task["text"]]:
                    raise ValueError("候选证据的用例和冻结条目不符")
                recorded[identity] = {"pool": [], "reachability": None, "work": None}
            elif tag == "REACH":
                recorded[identity]["reachability"] = fields[3]
            elif tag == "WORK" and fields[2] == POOL_MODE:
                _, _, _, elapsed, budget, complete, edges, expanded, resident, pruned, count = fields
                recorded[identity]["work"] = {
                    "nanos": int(elapsed), "budget": budget, "complete": complete == "true",
                    "edges": int(edges), "expanded": int(expanded), "residents": int(resident),
                    "pruned": int(pruned), "count": int(count)}
            elif tag == "CAND" and fields[2] == POOL_MODE:
                pool = recorded[identity]["pool"]
                if int(fields[3]) != len(pool) + 1:
                    raise ValueError("候选缺行或乱序")
                pool.append(fields[4])
    if recorded.keys() != expected.keys():
        raise ValueError("候选证据缺少冻结试验用例")
    for case in recorded.values():
        if (case["work"] is None or case["reachability"] is None
                or case["work"]["count"] != len(case["pool"]) or len(set(case["pool"])) != len(case["pool"])):
            raise ValueError("候选证据不完整或含重复正文")
    return recorded


def compare(tasks, recorded, model):
    rows, groups = [], {}
    for task in tasks:
        identity, status, text = task["id"], task["status"], task["text"]
        actual = recorded.get(identity)
        ranks = dict(archived=None, bigram=None, trigram=None)
        elapsed = {}
        if actual is not None:
            pool = actual["pool"]
            ranks["archived"] = pool.index(text) + 1 if text in pool else None
            for order, label in ((2, "bigram"), (3, "trigram")):
                ranks[label], elapsed[label] = fixed_rank(pool, text, model, order)
        rows.append({"id": identity, "length": task["length_band"], "status": status, "ranks": ranks,
                     "elapsed_ns": elapsed, "reachability": actual["reachability"] if actual else None,
                     "work": actual["work"] if actual else None})
        for name in ("all-frozen", status, task["length_band"], f'{task["length_band"]}:{status}'):
            summary = groups.setdefault(name, Counter())
            summary["frozen"] += 1
            summary["attempted"] += actual is not None
            if actual is None:
                continue
            summary["target_in_pool"] += ranks["archived"] is not None
            summary["budget_exhausted"] += actual["work"]["budget"] != "None"
            summary["incomplete"] += not actual["work"]["complete"]
            summary[f'reachability:{actual["reachability"]}'] += 1
            for label, rank in ranks.items():
                for k in (1, 5, 10):
                    summary[f"{label}_match_at_{k}"] += rank is not None and rank <= k
            if (old := ranks["bigram"]) is not None:
                new = ranks["trigram"]
                summary["trigram_improved"] += new < old
                summary["trigram_same"] += new == old
                summary["trigram_regressed"] += new > old
    return rows, groups


def compare_round33(path, fixture, model, output):
    fixture_lock = CONTEXT_LOCKS[1]
    fixture_raw = read_locked(fixture, fixture_lock)
    read_locked(path, ROUND33_POOL)
    tasks = []
    for line in fixture_raw.decode("utf-8").splitlines()[1:]:
        identity, group, scheme, raw, text, previous = line.split("\t")
        if scheme != "full" or previous or "|" in text:
            raise ValueError("Round 33 开发对照需要固定的单目标无前文全拼")
        tasks.append({"id": identity, "status": group, "raw": raw,
                      "text": text, "length_band": "round33-frozen"})
    recorded = read_pool(path, fixture_lock["sha256"], tasks)
    rows, groups = compare(tasks, recorded, model)
    return {"fixture": fixture_lock, "pool": ROUND33_POOL, "comparisons": groups,
            "per_case_sha256": save_json(output / "round33-comparison.json", rows)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("corpus", "source-dir", "runtime", "lexical", "character", "word", "binary", "output",
                 "round33-pool"):
        parser.add_argument(f"--{flag}", type=Path, required=True)
    parser.add_argument("--prior", type=Path, nargs=3, required=True)
    parser.add_argument("--context", type=Path, nargs=2, required=True)
    args = parser.parse_args()

    train, tasks, metadata = prepare_dataset(args.corpus, args.source_dir, args.runtime, args.prior, args.context)
    args.output.mkdir(parents=True, exist_ok=False)
    frozen = save_json(args.output / "development.json", tasks)
    ready = [row for row in tasks if row["status"] in {"dictionary_unique", "ambiguous_within_limit"}]
    fixture = args.output / "cases.tsv"
    lines = ["id\tgroup\tscheme\traw\ttarget\tprevious"]
    lines.extend('{id}\t{status}\tfull\t{raw}\t{text}\t'.format(**row) for row in ready)
    fixture.write_bytes(("\n".join(lines) + "\n").encode("utf-8"))
    model, counts, model_raw = train_model(train)
    (args.output / "character-context.tsv").write_bytes(model_raw)
    metadata.update({"development_sha256": frozen, "tool_sha256": sha(Path(__file__).read_bytes()),
                     "python": sys.version, "unicode": unicodedata.unidata_version,
                     "character_context": {"sha256": sha(model_raw), "bytes": len(model_raw),
                                           "counts": counts, "count_floor": COUNT_FLOOR,
                                           "prior_weight": PRIOR_WEIGHT, "caps": CAPS,
                                           "probability_bits": PROBABILITY_BITS, "log2_units": 1024},
                     "formal_top1": None, "formal_top5": None, "formal_mrr": None})
    save_json(args.output / "preflight.json", metadata)
    fixture_sha, invocation = run_pool(args.binary, (args.runtime, args.lexical, args.character, args.word),
                                       fixture, args.output)
    pool = read_pool(args.output / "pool.log", fixture_sha, ready)
    rows, groups = compare(tasks, pool, model)
    summary = metadata | {"fixture_sha256": fixture_sha, "invocation": invocation, "comparisons": groups,
                          "round33": compare_round33(args.round33_pool, args.context[1], model, args.output),
                          "per_case_sha256": save_json(args.output / "comparison.json", rows)}
    save_json(args.output / "summary.json", summary)


if __name__ == "__main__":
    main()
