"""Capture single-index predicate assignments from pinned MongoDB explains.

Intersection candidates are retained in the JSON evidence but checked separately
from the single-index family in the BSON fixture.
"""
import json
import os
from itertools import product
from pathlib import Path
import socket
import subprocess
import tempfile

from bson import BSON, MinKey, MaxKey, json_util
from integration import client, process, wait_ready


def scans(value):
    if isinstance(value, dict):
        if value.get('stage') == 'IXSCAN':
            return [value]
        return [scan for child in value.values() for scan in scans(child)]
    if isinstance(value, list):
        return [scan for child in value for scan in scans(child)]
    return []


def endpoint(value):
    if value == 'MinKey':
        return MinKey()
    if value == 'MaxKey':
        return MaxKey()
    if value in ['-inf.0', 'inf.0']:
        return float('-inf' if value[0] == '-' else 'inf')
    if value == 'null':
        return None
    if value == 'nan.0':
        return float('nan')
    try:
        return json.loads(value)
    except ValueError as error:
        raise ValueError(f'Unknown index bound {value!r}') from error


def intervals(values, descending):
    result = []
    for value in values:
        left, right = value[1:-1].split(', ', 1)
        lower = {'value': endpoint(left), 'inclusive': value[0] == '['}
        upper = {'value': endpoint(right), 'inclusive': value[-1] == ']'}
        result.append([upper, lower] if descending else [lower, upper])
    return list(reversed(result)) if descending else result


def collect(connection):
    results = []
    group = 0
    for dataset in range(7):
        documents = []
        for i in range(8):
            x = [i % 3, i + 5] if dataset in [1, 4, 6] else i % 5
            y = [i % 4, 10 - i] if dataset == 2 else 7 - i
            value = {'x': x, 'y': y}
            documents.append({'_id': i, **({'a': [value, {'x': 9 - i, 'y': i}]} if dataset >= 3
                                          else {'a': x, 'b': y})})
        if dataset >= 5:
            documents = [{'_id': document['_id'], 'outer': [{'a': document['a']}]} for document in documents]
        array_path = 'outer.a' if dataset >= 5 else 'a'
        first, second = (array_path + '.x', array_path + '.y') if dataset >= 3 else ('a', 'b')
        conditions = [{'$gt': 5, '$lt': 2}, {'$gt': 2, '$gte': 5}, {'$lt': 5, '$lte': 2},
                      {'$in': [1, 6], '$gt': 3}, {'$ne': 1, '$gt': 3}, {'$all': [1, 6]},
                      {'$exists': True, '$gt': 3}, {'$type': 'array', '$gt': 3},
                      {'$mod': [2, 0], '$gt': 3}, {'$size': 2, '$gt': 3}]
        queries = [{first: condition} for condition in conditions]
        queries += [{first: {'$gte': 0}, second: {'$gt': 5, '$lt': 2}},
                    {first: {'$gte': 0}, second: {'$ne': 1, '$gt': 3}},
                    {first: {'$in': [1, 6]}, second: {'$all': [1, 6]}},
                    {'$and': [{first: {'$in': [0, 2]}}, {first: {'$in': [2, 4]}}]},
                    {'$and': [{first: 1}, {first: 1}]},
                    {'$and': [{first: {'$gte': 0}}, {'$and': [{second: {'$gt': 5}}]}, {second: {'$lt': 2}}]}]
        if dataset >= 3:
            queries += [{array_path: {'$elemMatch': {'x': condition, 'y': {'$gt': 1, '$lt': 6}}}}
                        for condition in conditions]
            queries += [{'$and': [{array_path: {'$elemMatch': {'x': {'$gt': 5}, 'y': 2}}},
                                  {array_path: {'$elemMatch': {'x': {'$lt': 2}, 'y': 6}}}]}]
        if dataset >= 5:
            queries += [{'outer': {'$elemMatch': {'a': {'$elemMatch': {'x': condition, 'y': {'$gt': 1, '$lt': 6}}}}}}
                        for condition in conditions]
        for a, b in product([1, -1], [1, -1]):
            database = connection.secondary_assignment_reference
            database.rows.insert_many(documents)
            pattern = {first: a, second: b}
            database.rows.create_index(list(pattern.items()), name='candidate')
            current = queries + ([{first: {'$all': values}} for values in [list(range(70)), list(reversed(range(70))), [1] * 70]]
                                 if dataset == 1 and a == 1 and b == 1 else [])
            for query in current:
                explain = database.command({'explain': {'find': 'rows', 'filter': query,
                                             'hint': 'candidate', 'projection': {'_id': 1}},
                                            'verbosity': 'allPlansExecution'})
                planner = explain['queryPlanner']
                plans = [planner['winningPlan'], *planner['rejectedPlans']]
                single = [scans(plan)[0] for plan in plans if len(scans(plan)) == 1]
                if not single:
                    # Empty intersections may be replaced by an EOF plan.
                    assert all(not scans(plan) for plan in plans), explain
                    continue
                expected = [[intervals(scan['indexBounds'][field], direction < 0)
                             for field, direction in pattern.items()] for scan in single]
                results.append({'group': group, 'documents': documents, 'pattern': pattern, 'query': query,
                                'assignments': expected, 'intersection_plans': len(plans) - len(single),
                                'explain': explain})
            connection.drop_database(database.name)
            group += 1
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
                results = collect(connection)
    (target / 'reference_secondary_assignments.json').write_text(json_util.dumps(results, indent=2))
    lines = ['# MongoDB 8.0.38 single-index assignments; reference_secondary_assignments.py']
    lines += [BSON.encode({k: v for k, v in row.items() if k != 'explain'}).hex() for row in results]
    (target / 'reference_secondary_assignments.hex').write_text('\n'.join(lines) + '\n')
    print(len(results), 'single-index assignment observations saved', flush=True)


if __name__ == '__main__':
    main()
