"""生成读音复核任务，校验双审并冻结本地研究决定。"""
import argparse
import csv
from collections import Counter
from datetime import datetime
from hashlib import sha256
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from tools.data_pipeline.annotation_workflow import SHA, canonical, require, source_digest

FORMAT = 'cloudleaf-reading-review-v1'
BOUNDARY = {'dictionary_derived': True, 'formal_gold': False, 'usage': 'research_only',
            'distribution_approved': False, 'formal_metrics': {'top1': None, 'top5': None, 'mrr': None}}


def read_json(path):
    return json.loads(path.read_text(encoding='utf-8'))


def identity(path):
    raw = path.read_bytes()
    return {'sha256': sha256(raw).hexdigest(), 'bytes': len(raw)}


def prepare(evidence, output):
    manifest_path = evidence / 'manifest.json'
    manifest = read_json(manifest_path)
    names = ('reading-evidence.jsonl', 'review-queue.jsonl', 'evaluation-boundary.json')
    require(manifest['format'] == 'cloudleaf-local-reading-evidence-v1'
            and manifest['usage'] == 'research_only' and manifest['production_approved'] is False,
            '证据格式或研究权限不符')
    require(all(identity(evidence / name) == manifest['outputs'][name] for name in names), '源证据 SHA 或大小不符')
    rows = [json.loads(line) for line in (evidence / names[0]).read_text(encoding='utf-8').splitlines()]
    queue = [json.loads(line) for line in (evidence / names[1]).read_text(encoding='utf-8').splitlines()]
    require(len(rows) == len(queue) == manifest['cases'], '读音与原审核队列数量不符')
    tasks, runtime = {}, []
    for row, pending in zip(rows, queue, strict=True):
        key = row['id']
        require(key not in tasks and all(row[k] == pending[k] for k in ('id', 'text_sha256', 'source_id'))
                and sha256(row['original_text'].encode()).hexdigest() == row['text_sha256'], '原文或任务绑定不符')
        tasks[key] = {'evidence': row, 'reasons': pending['reasons']}
        preferred = next((h for h in row['hypotheses'] if h['within_keyboard_limit']), None)
        if preferred:
            raw = ''.join(preferred['syllables'])
            require(raw.isascii() and raw.isalpha() and raw.islower()
                    and len(raw) == preferred['keyboard_bytes'] <= manifest['limits']['keyboard_bytes'],
                    '研究按键与证据不符')
            runtime.append((key, 'reading-evidence', 'full', raw, row['original_text'], ''))
    packet = {'format': FORMAT, **BOUNDARY, 'evidence_manifest': identity(manifest_path),
              'source_evidence': manifest['reading_sources'], 'tasks': tasks}
    binding = source_digest(packet)
    output.mkdir(parents=True, exist_ok=False)
    (output / 'packet.json').write_bytes(canonical(packet))
    task_sha256 = {key: source_digest(task) for key, task in tasks.items()}
    for slot in ('review-a', 'review-b', 'arbitration'):
        (output / f'{slot}.json').write_bytes(canonical({
            'format': FORMAT, 'packet_sha256': binding, 'person_id': None, 'authorization_sha256': None,
            'task_sha256': task_sha256,
            'decisions': {key: None for key in tasks}}))
    with (output / 'research-cases.tsv').open('x', encoding='utf-8', newline='') as stream:
        writer = csv.writer(stream, delimiter='\t', lineterminator='\n')
        writer.writerow(('id', 'group', 'scheme', 'raw', 'target', 'previous'))
        writer.writerows(runtime)
    files = {p.name: identity(p) for p in sorted(output.iterdir())}
    result = {**BOUNDARY, 'format': FORMAT, 'packet_sha256': binding, 'pending': len(tasks),
              'runtime_derived': len(runtime), 'tool': identity(Path(__file__)), 'files': files}
    (output / 'manifest.json').write_bytes(canonical(result))
    return result


def read_decisions(packet, path):
    form = read_json(path)
    require(form['format'] == FORMAT and form['packet_sha256'] == source_digest(packet), '表单未绑定当前审核包')
    require(set(form['decisions']) == set(packet['tasks']), '表单任务清单与审核包不一致')
    active = {key: value for key, value in form['decisions'].items() if value is not None}
    if active:
        person, authorization = form['person_id'], form['authorization_sha256']
        require(isinstance(person, str) and person and person == person.strip()
                and isinstance(authorization, str) and SHA.fullmatch(authorization), '缺少审核人员标识或授权指纹')
        for key, decision in active.items():
            require(decision['evidence_sha256'] == source_digest(packet['tasks'][key]), f'{key} 当前任务与决议不匹配')
            require(isinstance(decision['reason'], str) and decision['reason'].strip(), f'{key} 缺少理由')
            when = datetime.fromisoformat(decision['reviewed_at'])
            require(when.tzinfo is not None, f'{key} 审核时间必须带时区')
            index = decision['hypothesis_index']
            approved = type(index) is int and 0 <= index < len(packet['tasks'][key]['evidence']['hypotheses'])
            require((decision['action'] == 'select' and approved)
                    or (decision['action'] == 'reject' and index is None), f'{key} 决议或读音编号无效')
    return form, active


def audit(packet_path, review_a, review_b, arbitration):
    packet = read_json(packet_path)
    manifest = read_json(packet_path.with_name('manifest.json'))
    require(packet['format'] == FORMAT and identity(packet_path) == manifest['files']['packet.json']
            and source_digest(packet) == manifest['packet_sha256'], '审核包与准备清单未绑定')
    forms = [read_decisions(packet, path) for path in (review_a, review_b, arbitration)]
    people = [form['person_id'] for form, active in forms if active]
    require(len(set(people)) == len(people), '两位审核者与仲裁者必须相互独立')
    status, decisions = {}, {}
    for key in packet['tasks']:
        a, b, tie = (active.get(key) for _, active in forms)
        if a is None or b is None:
            require(tie is None, f'{key} 独立双审未完成，不能仲裁')
            status[key] = 'pending'
        elif (a['action'], a['hypothesis_index']) == (b['action'], b['hypothesis_index']):
            require(tie is None, f'{key} 两份决议一致，无需仲裁')
            decisions[key] = a
        elif tie is None:
            status[key] = 'needs-arbitration'
        else:
            decisions[key] = tie
        if key in decisions:
            status[key] = 'selected' if decisions[key]['action'] == 'select' else 'rejected'
    return {**BOUNDARY, 'format': FORMAT, 'counts': dict(Counter(status.values())), 'status': status,
            'packet_sha256': source_digest(packet), 'forms': [identity(path) for path in (review_a, review_b, arbitration)],
            'human_identity_independently_verified': False, 'decisions': decisions}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='command', required=True)
    new = commands.add_parser('prepare')
    new.add_argument('evidence', type=Path)
    new.add_argument('output', type=Path)
    for command in ('audit', 'freeze'):
        verifier = commands.add_parser(command)
        for name in ('packet', 'review_a', 'review_b', 'arbitration'):
            verifier.add_argument(name, type=Path)
        if command == 'freeze':
            verifier.add_argument('output', type=Path)
    args = parser.parse_args()
    try:
        if args.command == 'prepare':
            print(canonical(prepare(args.evidence, args.output)).decode(), end='')
            return 0
        result = audit(args.packet, args.review_a, args.review_b, args.arbitration)
        pending = len(result['decisions']) != len(result['status'])
        if args.command == 'freeze' and not pending:
            with args.output.open('xb') as stream:
                stream.write(canonical({**result, 'freeze_version': 1, 'tool': identity(Path(__file__))}))
        print(canonical({key: value for key, value in result.items() if key not in ('decisions', 'status')}).decode(), end='')
        return 2 if pending else 0
    except (OSError, ValueError, TypeError, KeyError) as error:
        parser.exit(1, f'{error}\n')


if __name__ == '__main__':
    sys.exit(main())
