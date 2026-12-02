#!/usr/bin/env python3
"""Check recorded attachment histories against the pinned SQLite C oracle."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tomllib


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--oracle', type=Path, required=True)
    parser.add_argument('--fixtures', type=Path, required=True)
    parser.add_argument('--pin', type=Path, required=True)
    parser.add_argument('--evidence', type=Path, required=True)
    parser.add_argument('--expected-cases', type=int, default=32)
    args = parser.parse_args()
    pin = tomllib.loads(args.pin.read_text())
    reference = json.loads(args.fixtures.read_text())
    assert reference['sqlite_version'] == pin['version']
    assert reference['sqlite_source_id'] == pin['source_id']
    assert args.expected_cases > 0
    assert len(reference['cases']) == args.expected_cases
    assert len({case['name'] for case in reference['cases']}) == args.expected_cases
    args.evidence.mkdir(exist_ok=False)
    count = 0
    for case in reference['cases']:
        directory = args.evidence / case['name']
        directory.mkdir()
        inputs = []
        for step in case['steps']:
            sql = step['sql']
            if sql.startswith("ATTACH 'aux' AS "):
                sql = sql.replace("'aux'", "'" + str(directory / 'aux.db').replace("'", "''") + "'", 1)
            payload = sql.encode()
            inputs.append(f"{step['connection']} {len(payload)}\n".encode() + payload)
        payload = b''.join(inputs)
        (directory / 'input').write_bytes(payload)
        result = subprocess.run([str(args.oracle), str(directory / 'main.db')], input=payload, capture_output=True, timeout=30, check=True)
        (directory / 'stdout.jsonl').write_bytes(result.stdout)
        (directory / 'stderr').write_bytes(result.stderr)
        rows = [json.loads(line) for line in result.stdout.splitlines()]
        assert rows[0] == {'version': pin['version'], 'source_id': pin['source_id']}
        assert len(rows) == 1 + 2 * len(case['steps'])
        for index, step in enumerate(case['steps']):
            assert rows[1 + 2 * index] == step['result'], (case['name'], index, step['sql'], rows[1 + 2 * index])
            assert rows[2 + 2 * index]['autocommit'] == step['autocommit'], (case['name'], index)
        count += len(case['steps'])
        print('PASS', case['name'], len(case['steps']), flush=True)
    def digest(path):
        return hashlib.sha256(path.read_bytes()).hexdigest()
    record = dict(cases=args.expected_cases, steps=count, oracle_sha256=digest(args.oracle), fixtures_sha256=digest(args.fixtures), script_sha256=digest(Path(__file__)), sqlite_version=pin['version'], sqlite_source_id=pin['source_id'])
    (args.evidence / 'validated.json').write_text(json.dumps(record, indent=2) + '\n')


if __name__ == '__main__':
    main()
