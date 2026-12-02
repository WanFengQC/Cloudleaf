"""在固定 Tatoeba 本地研究范围内对照同一分词的 unigram 与 bigram。"""
import argparse
from collections import Counter, defaultdict
import gzip
import json
import math
from pathlib import Path

from build_word_context import (BOS, EOS, POLICY, ROOT, SPLIT_SALT, UNKNOWN, corpus_receipt, load_train,
                                is_han, overlap_index, protected_development, read_lexicon, read_locked,
                                segment, sha, canonical)


def measure(lexicon, corpus_dir, source_dir, output):
    policy_raw = POLICY.read_bytes()
    policy = json.loads(policy_raw)
    lock = policy['sources']['tatoeba-cmn-r16']
    if lock['permitted_scope'] != 'local_research_training' or lock['production_approved']:
        raise ValueError('语料来源的本地研究权限定界已变化')
    lexicon_sha = sha(lexicon.read_bytes())
    pin = policy['lexicons'][lexicon_sha]
    if pin['usage'] != 'fixed_research_baseline':
        raise ValueError('分词必须绑定已审查的固定基线')
    entries, _ = read_lexicon(read_locked(lexicon, {'bytes': pin['bytes'], 'sha256': lexicon_sha}))
    vocabulary = set(entries)
    widths = sorted({len(word) for word in vocabulary}, reverse=True)
    train_file, exclusions, _ = corpus_receipt(lock, corpus_dir, source_dir, None)
    dev = [json.loads(line) for line in read_locked(corpus_dir / 'dev-fragments.jsonl', lock['dev_fragments']).splitlines()]
    if not all(int(sha((SPLIT_SALT + r['family']).encode())[:16], 16) % 100 in range(80, 90)
               and sha(r['text'].encode()) == r['sha256'] and all(map(is_han, r['text'])) for r in dev):
        raise ValueError('固定开发诊断分区或正文身份不符')
    wiki = policy['sources']['wikinews-zh-r17']['development_tasks']
    external = protected_development([json.loads(line) for line in gzip.decompress(
        read_locked(ROOT / wiki['path'], wiki)).splitlines()])
    # 冻结分区已有精确排除；附加规范文本散列和片段近重复隔离只影响本次研究。
    diagnostic = overlap_index((index, row['text']) for index, row in enumerate(dev))
    quick, features, postings = external
    quick.update(diagnostic[0])
    features.update(diagnostic[1])
    for shingle, identities in diagnostic[2].items():
        postings.setdefault(shingle, set()).update(identities)
    train, exclusions_stats = load_train(train_file, exclusions, external)
    if {r['family'] for r in train} & {r['family'] for r in dev}:
        raise ValueError('冻结来源内家族跨训练和开发')
    tokens, unigram, pairs, histories = Counter(), Counter(), Counter(), Counter()
    per_sentence = defaultdict(set)
    for row in train:
        words = list(segment(row['text'], vocabulary, widths))
        per_sentence[row['sentence_id']].update(word for word in words if word != UNKNOWN)
        tokens.update(words)
        unigram.update([*words, EOS])
        transitions = list(zip([BOS, *words], [*words, EOS], strict=True))
        pairs.update(transitions)
        histories.update(previous for previous, _ in transitions)
    document = Counter(word for words in per_sentence.values() for word in words)
    denominator = sum(tokens.values())
    # <unk> 是标记，统计时保留求和分母，但不把它输出为真实词频。
    if not denominator:
        raise ValueError('未观察到词元')
    statistic_rows = [
        {'surface': word, 'token_count': count, 'document_count': document[word],
         'token_frequency': count / denominator, 'document_frequency': document[word] / len(per_sentence),
         'zipf': math.log10(count / denominator * 1_000_000_000)}
        for word, count in sorted(tokens.items()) if word != UNKNOWN]
    normalizer = sum(unigram.values()) + len(set(unigram) | {UNKNOWN})
    total_unigram = total_bigram = total_terms = 0
    rows = []
    for row in dev:
        words = [word if word in unigram else UNKNOWN for word in segment(row['text'], vocabulary, widths)]
        losses = [0.0, 0.0]
        for previous, word in zip([BOS, *words], [*words, EOS], strict=True):
            first = (unigram[word] + 1) / normalizer
            second = (pairs[previous, word] + 4 * first) / (histories[previous] + 4)
            losses[0] -= math.log(first)
            losses[1] -= math.log(second)
        width = len(words) + 1
        rows.append({'sha256': row['sha256'], 'terms': width, 'unigram_nll': losses[0], 'bigram_nll': losses[1]})
        total_unigram += losses[0]
        total_bigram += losses[1]
        total_terms += width
    output.mkdir(parents=True, exist_ok=False)
    for name, records in (('observed-frequency.jsonl', statistic_rows), ('ablation-loss.jsonl', rows)):
        (output / name).write_text(''.join(json.dumps(row, ensure_ascii=False, sort_keys=True) + '\n' for row in records),
                                   encoding='utf-8', newline='\n')
    report = {'schema_version': 1, 'usage': 'research_only', 'model_shared_source_family': lock['source_family'],
              'source_revision': lock['revision'], 'source_policy_sha256': sha(policy_raw),
              'lexicon_sha256': lexicon_sha, 'training_original_sha256': lock['train_fragments']['sha256'],
              'diagnostic_original_sha256': lock['dev_fragments']['sha256'],
              'train_effective_sha256': sha(''.join(r['sha256'] + '\n' for r in train).encode()),
              'segmentation_code_sha256': sha(Path(__file__).with_name('build_word_context.py').read_bytes()),
              'tool_sha256': sha(Path(__file__).read_bytes()), 'segmentation': 'minimum-unknown/minimum-tokens/longest-left',
              'train_counts': dict(exclusions_stats), 'token_denominator': denominator,
              'token_unknown_markers': tokens[UNKNOWN], 'document_unit': 'one eligible distinct retained source sentence ID',
              'documents': len(per_sentence), 'observed_surfaces': len(statistic_rows),
              'dev_fragments': len(dev), 'dev_families': len({r['family'] for r in dev}),
              'dev_terms_scored': total_terms, 'smoothing': 'unigram add-one; bigram four unigram pseudo-observations',
              'unigram_perplexity': math.exp(total_unigram / total_terms),
              'bigram_perplexity': math.exp(total_bigram / total_terms),
              'formal_metrics': {'top1': None, 'top5': None, 'mrr': None}, 'production_frequency': 'unknown',
              'outputs': {p.name: sha(p.read_bytes()) for p in sorted(output.iterdir())}}
    (output / 'report.json').write_text(json.dumps(report, ensure_ascii=False, sort_keys=True, indent=2) + '\n',
                                      encoding='utf-8', newline='\n')
    return report


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('lexicon', 'corpus', 'source', 'output'):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    print(json.dumps(measure(args.lexicon, args.corpus, args.source, args.output), ensure_ascii=False))
