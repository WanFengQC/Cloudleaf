"""重放冻结开发召回分母，追踪已观察的失召回阶段。"""

from __future__ import annotations

import argparse
from collections import Counter
import json
from pathlib import Path
import unicodedata

from audit_round34_language import (
    ARCHIVED_IMPLEMENTATION, ARCHIVED_RUST, BASE_RUNTIME, CONTEXT_LOCKS, POOL_MODE,
    RUST_INPUTS, mapping, read_locked, save_json, sha,
)

LOCKS = {
    "development.json": "22b0ab7c9f1da1a8527f3d1c585b51fc717709bb0b2ae4b75099aa5561f4543c",
    "cases.tsv": "368e1eb56cb9339cfb9808c430aaeef0423764ef1c032053577864e9c8e46621",
    "pool.log": "9d50e7e8a835507170d0ff06471b9ccd82d4b5dcbe992f838d24f14f5742f32f",
}
LOCK_BYTES = {"development.json": 367_308, "cases.tsv": 28_484, "pool.log": 47_457_821}
UNIHAN_SHA = "1b13b199440c0ca9b59074de9100f58c6a0b847b12a7b986e1b752084ff60f8e"
CEDICT_RECORDS_SHA = "168f4579a7d72c87c41a9b2bde0d5f65f1537c65b64e107ea60bbf409f7fd072"
READY = {"dictionary_unique", "ambiguous_within_limit"}
WORK_MODES = ("lexical10", "character-exact", "old-context", POOL_MODE, "fusion-char")
DISPLAY = "archive-display"
HISTORICAL = {"review-01", "review-02", "review-03", "review-04", "review-12", "review-20"}
HEADER = ["id", "group", "scheme", "raw", "target", "previous"]


def parse_cases(contents):
    header, *lines = contents.splitlines()
    if header.split("\t") != HEADER:
        raise ValueError("研究夹具表头不符")
    cases = {}
    for line in lines:
        case, group, scheme, raw, targets, previous = line.split("\t")
        if case in cases:
            raise ValueError(f"重复研究用例 {case}")
        cases[case] = (group, scheme, raw, targets, previous)
    return cases


def parse_archive(contents, identities, cases):
    header, *lines = contents.splitlines()
    if header.split("\t")[:-1] != ["IDENTITY", *identities]:
        raise ValueError("候选归档身份不符")
    recorded = {}
    for line in lines:
        tag, case, *fields = line.split("\t")
        if tag == "CASE":
            if case in recorded or fields[:-1] != [
                *cases[case][:-1], cases[case][-1] or "-",
            ]:
                raise ValueError(f"实际候选用例不符 {case}")
            recorded[case] = {"graph_ns": int(fields[-1]), "reach": {}, "work": {},
                              "states": {}, "candidates": {}, "fusion": None}
            continue
        row = recorded[case]
        if tag == "REACH":
            target, reach = fields
            if target in row["reach"] or reach not in {"Some(true)", "Some(false)", "None"}:
                raise ValueError(f"图到达性不一致 {case}")
            row["reach"][target] = reach
        elif tag == "WORK":
            mode, nanos, budget, complete, edges, expansions, resident, pruned, count = fields
            if mode in row["work"] or complete not in {"true", "false"}:
                raise ValueError(f"候选阶段工作量无效 {case}/{mode}")
            row["work"][mode] = {
                "ns": int(nanos), "budget": budget, "complete": complete == "true",
                "edges": int(edges), "expansions": int(expansions), "resident_high_water": int(resident),
                "width_pruned": int(pruned), "count": int(count),
            }
        elif tag == "STATE":
            mode, merges, unreachable, graph_budget, waiting = fields
            if mode in row["states"] or waiting not in {"true", "false"}:
                raise ValueError(f"候选阶段状态无效 {case}/{mode}")
            row["states"][mode] = {
                "prefix_merges": int(merges), "suffix_unreachable_extensions": int(unreachable),
                "graph_budget": graph_budget, "waiting": waiting == "true",
            }
        elif tag in {"CAND", "DISPLAY"}:
            mode, rank, text, *_ = fields if tag == "CAND" else [DISPLAY, *fields]
            candidates = row["candidates"].setdefault(mode, [])
            if int(rank) != len(candidates) + 1:
                raise ValueError(f"候选缺行或乱序 {case}/{mode}")
            candidates.append(text)
        elif tag == "FUSION":
            if row["fusion"] is not None:
                raise ValueError(f"重复融合记录 {case}")
            raw = tuple(map(int, fields))
            row["fusion"] = dict(zip(("ns", "lexical_expansions", "char_expansions",
                                      "lexical_resident", "char_resident", "lexical_count",
                                      "union_count"), raw, strict=True))
        else:
            raise ValueError(f"未知候选事件 {tag}")
    if recorded.keys() != cases.keys():
        raise ValueError("候选归档缺少冻结用例")
    for case, row in recorded.items():
        if (set(row["work"]) != set(WORK_MODES)
                or set(row["states"]) != {POOL_MODE, "fusion-char"}
                or set(row["reach"]) != set(cases[case][3].split("|"))
                or row["fusion"] is None):
            raise ValueError(f"候选阶段证据缺失 {case}")
        for mode, work in row["work"].items():
            candidates = row["candidates"].get(mode, [])
            if len(candidates) != work["count"] or len(set(candidates)) != len(candidates):
                raise ValueError(f"候选数量不一致或正文重复 {case}/{mode}")
    return recorded


def pool_observation(row, targets):
    ranks = {}
    for mode in (*WORK_MODES, DISPLAY):
        candidates = row["candidates"].get(mode, [])
        ranks[mode] = next((index for index, text in enumerate(candidates, 1) if text in targets), None)
    exact = row["work"]["character-exact"]
    bounded = row["work"][POOL_MODE]
    if ranks[POOL_MODE]:
        cutoff = "present"
    elif (all(value == "Some(true)" for value in row["reach"].values())
          and exact["complete"] and exact["budget"] == "None"):
        if ranks["character-exact"] and bounded["budget"] == "None" and bounded["width_pruned"]:
            cutoff = "bounded_search_loss_against_complete_same_ranker"
        elif ranks["character-exact"]:
            cutoff = "different_bounded_result_undetermined"
        else:
            cutoff = "outside_guaranteed_character_top50"
    else:
        cutoff = "undetermined"
    in_union = ranks["lexical10"] is not None or ranks["fusion-char"] is not None
    if ranks[DISPLAY]:
        display = "displayed"
    elif in_union:
        display = "removed_by_display_cutoff"
    else:
        display = "absent_from_both_fusion_sources"
    return {
        "target_reach": row["reach"], "ranks": ranks, "graph_ns": row["graph_ns"],
        "work": row["work"], "states": row["states"], "fusion": row["fusion"],
        "pool_evidence": cutoff, "display_evidence": display,
        "target_pruning_event": "undetermined",
    }


def lexical_readings(data):
    marker, header, *rows = data.splitlines()
    if marker != "# cloudleaf-lexicon-v2" or header.split("\t")[:3] != ["id", "pinyin", "text"]:
        raise ValueError("运行词典格式不符")
    readings = {}
    for row in rows:
        _, pinyin, text, *_ = row.split("\t")
        readings.setdefault(text, set()).add(tuple(pinyin.split(" ")))
    return readings


def cedict_variants(contents, readings):
    aliases = {}
    for line in contents.splitlines():
        entry = json.loads(line)
        if entry["text"] not in readings:
            continue
        for text in (entry["traditional"], entry["simplified"]):
            if text != entry["text"] and text not in readings:
                aliases.setdefault(text, set()).add(tuple(entry["pinyin"]))
    return aliases


def reading_observation(tasks, cedict, unihan, aliases):
    # 候选仅用于开发诊断，保留原字形及原 229 条分母。
    widths = sorted({len(word) for word in cedict if len(word) <= 24})
    alias_widths = sorted(set(widths) | {len(word) for word in aliases if len(word) <= 24})
    with_alias = cedict | aliases
    character_only = {text: options for text, options in unihan.items() if len(text) == 1}
    with_unihan = cedict | {
        text: cedict.get(text, set()) | readings for text, readings in character_only.items()
    }
    checkpoints = ("cedict_replayed", "cedict_aliases", "cedict_plus_unihan")
    result = {}
    for task in tasks:
        if task["status"] != "unmappable":
            continue
        text = task["text"]
        nfc_changed = unicodedata.normalize("NFC", text) != text
        nfkc_changed = unicodedata.normalize("NFKC", text) != text
        status, syllables = mapping(text, cedict, widths)
        if status != "unmappable":
            raise ValueError(f"原始读音缺失不可复现 {task['id']}")
        missing_cedict = sorted({ch for ch in text if ch not in cedict})
        missing_unihan = sorted({ch for ch in text if ch not in character_only})
        comparisons = ((status, syllables), mapping(text, with_alias, alias_widths),
                       mapping(text, with_unihan, sorted({1, *widths})))
        result[task["id"]] = {
            "nfc_changes_text": nfc_changed, "nfkc_changes_text": nfkc_changed,
            "missing_cedict_character_readings": missing_cedict,
            "missing_unihan_character_readings": missing_unihan,
            "diagnostic_readings": {
                mode: {"status": record[0], "syllables": record[1]}
                for mode, record in zip(checkpoints, comparisons, strict=True)
            },
            "formal_gold": False,
        }
    return result


def read_candidate_replay(contents, cases):
    header, *lines = contents.splitlines()
    if header.split("\t")[:4] != ["READY", *RUST_INPUTS[:3]]:
        raise ValueError("实际 InputEngine 归档身份不符")
    observed = {}
    for line in lines:
        tag, case, policy, *fields = line.split("\t")
        if case not in cases:
            continue
        entry = observed.setdefault((case, policy), {"times_ns": [], "display": [], "applied": None,
                                                    "lanes": None, "final_key_budget": None})
        if tag == "KEY":
            if int(fields[0]) != len(entry["times_ns"]):
                raise ValueError(f"实际 InputEngine 按键缺失 {case}/{policy}")
            entry["times_ns"].append(int(fields[1]))
            entry["final_key_budget"] = fields[5]
        elif tag == "CANDIDATE":
            if int(fields[0]) != len(entry["display"]) + 1:
                raise ValueError(f"实际 InputEngine 候选顺序不符 {case}/{policy}")
            entry["display"].append({"rank": int(fields[0]), "text": fields[1],
                                     "candidate_id": fields[2], "path": fields[3]})
        elif tag == "LANES":
            entry["lanes"] = fields
        elif tag == "APPLIED":
            if entry["applied"] is not None:
                raise ValueError(f"重复 Applied {case}/{policy}")
            entry["applied"] = {"rank": int(fields[0]), "text": fields[1]}
    for (case, policy), entry in observed.items():
        if len(entry["times_ns"]) != len(cases[case][2]):
            raise ValueError(f"未记录完整 InputEngine 按键 {case}/{policy}")
        targets = cases[case][3].split("|")
        entry["rank"] = next((row["rank"] for row in entry["display"] if row["text"] in targets), None)
        applied = entry["applied"]
        if applied is not None and not any(
            row["rank"] == applied["rank"] and row["text"] == applied["text"] for row in entry["display"]
        ):
            raise ValueError(f"Applied 与实际候选不符 {case}/{policy}")
    return observed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("round34", "runtime", "unihan", "cedict-records", "historical-fixture",
                 "historical-pool", "candidate-replay", "output"):
        parser.add_argument(f"--{flag}", type=Path, required=True)
    args = parser.parse_args()

    frozen = {name: read_locked(args.round34 / name, {"sha256": expected, "bytes": LOCK_BYTES[name]})
              for name, expected in LOCKS.items()}
    prior_run = json.loads((args.round34 / "invocation.json").read_text(encoding="utf-8"))
    if (prior_run["rust_implementation"], prior_run["binary_sha256"], prior_run["exit_code"],
        prior_run["stdout_sha256"]) != (ARCHIVED_IMPLEMENTATION, ARCHIVED_RUST, 0, LOCKS["pool.log"]):
        raise ValueError("固定候选的归档命令回执不符")
    tasks = json.loads(frozen["development.json"])
    task_by_id = {item["id"]: item for item in tasks}
    expected_cases = {item["id"]: (item["status"], "full", item["raw"], item["text"], "")
                      for item in tasks if item["status"] in READY}
    actual_cases = parse_cases(frozen["cases.tsv"].decode("utf-8"))
    status_counts = Counter(item["status"] for item in tasks)
    if (len(tasks) != 480 or len(task_by_id) != 480 or actual_cases != expected_cases
            or status_counts != {"dictionary_unique": 27, "ambiguous_within_limit": 221,
                                  "unmappable": 229, "ambiguous_over_limit": 3}):
        raise ValueError("固定开发分母不符")

    pool = parse_archive(frozen["pool.log"].decode("utf-8"), [*RUST_INPUTS, LOCKS["cases.tsv"]], actual_cases)
    pool_rows = {case: pool_observation(row, [actual_cases[case][3]]) for case, row in pool.items()}
    if any(set(r["target_reach"].values()) != {"Some(true)"} for r in pool_rows.values()):
        raise ValueError("已冻结的词格到达性不符")
    missed = [case for case, row in pool_rows.items() if row["ranks"][POOL_MODE] is None]
    if len(missed) != 57:
        raise ValueError("原字符池缺席分母不符")

    historical_fixture = read_locked(args.historical_fixture, CONTEXT_LOCKS[0]).decode("utf-8")
    all_historical = parse_cases(historical_fixture)
    historical_log = read_locked(args.historical_pool,
        {"bytes": 3_376_670, "sha256": "d96c9fd5af0880c625641368e60895fae17a1d4d26f4664bd3825bc1610156b8"})
    history_pool = parse_archive(historical_log.decode("utf-8"), [*RUST_INPUTS, CONTEXT_LOCKS[0]["sha256"]],
                                 all_historical)
    historical = {case: all_historical[case] for case in sorted(HISTORICAL)}
    for case, row in historical.items():
        pool_rows[case] = pool_observation(history_pool[case], row[3].split("|"))

    replay_raw = read_locked(args.candidate_replay,
        {"bytes": 3_386_701, "sha256": "008a2d8bb8bbde0b39a358eefabccce04325186889db7e51eb58cada4f5a24b4"})
    long = {"rescue-04": ("long", "assisted", "mingzaojidedaifna", "明早记得带饭", "")}
    replay = read_candidate_replay(replay_raw.decode("utf-8"), historical | long)
    if len(replay) != (len(historical) + len(long)) * 5:
        raise ValueError("历史难例及长句救援档的策略回放缺失")

    cedict_bytes = read_locked(args.runtime, {"sha256": BASE_RUNTIME, "bytes": 23_602_173})
    cedict = lexical_readings(cedict_bytes.decode("utf-8"))
    unihan_bytes = read_locked(args.unihan, {"sha256": UNIHAN_SHA, "bytes": 5_195_378})
    unihan = lexical_readings(unihan_bytes.decode("utf-8"))
    source_bytes = read_locked(args.cedict_records, {"sha256": CEDICT_RECORDS_SHA, "bytes": 77_117_585})
    aliases = cedict_variants(source_bytes.decode("utf-8"), cedict)
    readings = reading_observation(tasks, cedict, unihan, aliases)

    rows = [{
        "id": case, "length_band": task["length_band"], "text_sha256": task["text_sha256"],
        "frozen_status": task["status"], "original_character_pool_miss": case in missed,
        "archive": pool_rows.get(case), "reading_diagnostic": readings.get(case),
    } for case, task in task_by_id.items()]
    candidates = {case: actual_cases[case] for case in missed} | historical | long
    fixture = "\t".join(HEADER) + "\n" + "".join("\t".join((case, *row)) + "\n" for case, row in candidates.items())
    rows_report = {
        "frozen": rows, "miss_ids": missed,
        "historical": {case: pool_rows[case] for case in historical},
        "round34_input_engine": {f"{case}/{policy}": row for (case, policy), row in sorted(replay.items())},
        "fixture_targets": {case: row[3].split("|") for case, row in candidates.items()},
    }
    counts = {name: dict(Counter(pool_rows[case][name] for case in missed))
              for name in ("pool_evidence", "display_evidence")}
    counts["budgets"] = {mode: dict(Counter(pool_rows[case]["work"][mode]["budget"] for case in missed))
                         for mode in WORK_MODES}
    counts["ranks"] = {mode: sum(pool_rows[case]["ranks"][mode] is not None for case in missed)
                       for mode in (*WORK_MODES, DISPLAY)}
    counts["reading_diagnostics"] = {
        mode: dict(Counter(row["diagnostic_readings"][mode]["status"] for row in readings.values()))
        for mode in ("cedict_replayed", "cedict_aliases", "cedict_plus_unihan")
    }
    counts["reading_status"] = {
        "missing_cedict_single_character_reading": sum(
            bool(row["missing_cedict_character_readings"]) for row in readings.values()),
        "nfkc_changes_text": sum(row["nfkc_changes_text"] for row in readings.values()),
    }
    output = args.output
    output.mkdir(parents=True, exist_ok=False)
    fixture_path = output / "miss-history-rescue.tsv"
    fixture_path.write_text(fixture, encoding="utf-8", newline="\n")
    summary = {
        "source_implementation": ARCHIVED_IMPLEMENTATION, "source_candidate_exe_sha256": ARCHIVED_RUST,
        "frozen_all": len(tasks), "frozen_status": status_counts,
        "attempted": len(pool), "retained": len(pool) - len(missed), "missed": len(missed),
        "history_and_long": len(historical) + len(long), "stage_evidence_on_miss": counts,
        "inputs": LOCKS | {"runtime": BASE_RUNTIME, "unihan": UNIHAN_SHA, "cedict-records": CEDICT_RECORDS_SHA,
                           "historical-fixture": CONTEXT_LOCKS[0]["sha256"], "historical-pool": sha(historical_log),
                           "candidate-replay": sha(replay_raw)},
        "tool_sha256": sha(Path(__file__).read_bytes()),
        "fixture_sha256": sha(fixture_path.read_bytes()),
        "per_case_sha256": save_json(output / "diagnosis.json", rows_report),
        "formal": {"top1": None, "top5": None, "mrr": None},
    }
    save_json(output / "summary.json", summary)
    print(json.dumps(summary, ensure_ascii=False, sort_keys=True))


if __name__ == "__main__":
    main()
