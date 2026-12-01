"""Capture pinned secondary IXSCAN/FETCH work steps for native executors.

Run inside the build container. Inspect the generated JSON and BSON-hex fixture
under CARGO_TARGET_DIR before copying the fixture into the native test directory.
"""
import json
import os
from itertools import product
from pathlib import Path
import socket
import subprocess
import tempfile

from bson import BSON, json_util
from integration import client, process, wait_ready


def stage(value, name):
    if isinstance(value, dict):
        if value.get('stage') == name:
            return value
        for child in value.values():
            found = stage(child, name)
            if found is not None:
                return found
    if isinstance(value, list):
        for child in value:
            found = stage(child, name)
            if found is not None:
                return found
    return None


def collect(connection):
    scalar = [{'_id': i, 'a': i // 3, 'b': i % 3} for i in range(12)]
    multikey = [{'_id': i, 'a': [i % 4, (i + 2) % 7], 'b': (i * 5) % 7} for i in range(12)]
    trailing_array = [{'_id': i, 'a': i // 3, 'b': [i % 5, (i + 2) % 7]} for i in range(12)]
    queries = [{}, {'a': 1}, {'a': {'$in': [0, 2]}}, {'a': {'$gt': 1}},
               {'a': {'$ne': 1}}, {'b': {'$in': [0, 2]}},
               {'a': {'$gte': 1}, 'b': {'$gte': 1}},
               {'a': {'$in': [0, 2]}, 'b': {'$in': [1, 3]}},
               {'a': 1, 'b': {'$gt': 1, '$lt': 3}}, {'a': {'$in': []}},
               {'a': {'$exists': True}, 'b': {'$in': [0, 2]}},
               {'a': {'$type': 'array'}, 'b': 1}]
    results = []
    group = 0
    for dataset, documents in enumerate([[], scalar, multikey, trailing_array]):
        for a, b in product([1, -1], [1, -1]):
            database = connection.secondary_work_reference
            database.create_collection('rows')
            if documents:
                database.rows.insert_many(documents)
            pattern = {'a': a, 'b': b}
            database.rows.create_index(list(pattern.items()), name='candidate')
            for query, reverse in product(queries, [False, True] if dataset < 2 else [False]):
                if dataset == 3 and query == {'a': 1, 'b': {'$gt': 1, '$lt': 3}}:
                    query = {'a': 1, 'b': {'$elemMatch': {'$gt': 1, '$lt': 3}}}
                command = {'find': 'rows', 'filter': query, 'hint': 'candidate', 'projection': {'_id': 1}}
                if reverse:
                    command['sort'] = {name: -direction for name, direction in pattern.items()}
                explain = database.command({'explain': command, 'verbosity': 'executionStats'})
                assert not explain['queryPlanner']['rejectedPlans'], explain
                assert stage(explain['queryPlanner']['winningPlan'], 'SORT') is None, explain
                stats = explain['executionStats']['executionStages']
                scan = stage(stats, 'IXSCAN')
                cursor = database.rows.find(query, {'_id': 1}).hint('candidate')
                if reverse:
                    cursor = cursor.sort(list(command['sort'].items()))
                ids = [row['_id'] for row in cursor]
                positions = []
                for limit in range(1, len(ids) + 1):
                    limited = database.command({'explain': dict(command, limit=limit), 'verbosity': 'executionStats'})
                    top = limited['executionStats']['executionStages']
                    assert top['stage'] == 'LIMIT', top
                    positions.append(top['inputStage']['works'])
                results.append({'group': group, 'documents': documents, 'pattern': pattern, 'query': query,
                                'reverse': reverse, 'ids': ids, 'positions': positions, 'works': stats['works'],
                                'keys': scan['keysExamined'] if scan else 0,
                                'seeks': scan['seeks'] if scan else 0,
                                'duplicates': scan['dupsDropped'] if scan else 0, 'explain': explain})
            group += 1
            connection.drop_database(database.name)
    return results


def main():
    target = Path(os.environ['CARGO_TARGET_DIR'])
    paths = json.loads((target / 'mongo-tools/paths.json').read_text())
    with tempfile.TemporaryDirectory() as data:
        with socket.socket() as reservation:
            reservation.bind(('127.0.0.1', 0))
            port = reservation.getsockname()[1]
        with process([paths['mongod'], '--dbpath', data, '--port', str(port), '--bind_ip',
                      '127.0.0.1', '--nounixsocket'], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as server:
            address = f'127.0.0.1:{port}'
            wait_ready(address, server)
            with client(address) as connection:
                rows = collect(connection)
    (target / 'reference_secondary_work.json').write_text(json_util.dumps(rows, indent=2))
    lines = ['# MongoDB 8.0.38 secondary execution steps; reference_secondary_work.py']
    lines += [BSON.encode({k: v for k, v in row.items() if k != 'explain'}).hex() for row in rows]
    (target / 'reference_secondary_work.hex').write_text('\n'.join(lines) + '\n')
    print(len(rows), 'secondary reference work observations saved', flush=True)


if __name__ == '__main__':
    main()
