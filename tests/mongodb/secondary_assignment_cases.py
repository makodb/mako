"""Driver results for conjunctions with one reference single-index plan.

Competing candidates are checked in the native assignment fixture; their runtime
trials and index intersections remain a separate execution increment.
"""
from itertools import groupby, product
from pathlib import Path

from bson import BSON
from aggregate_cases import compare
from cursor_batch_cases import trace


def secondary_assignment_cases(addresses, client):
    path = Path(__file__).resolve().parents[2] / 'crates/mako-mongodb/tests/fixtures/secondary_assignments.hex'
    cases = [BSON(bytes.fromhex(line)).decode() for line in path.read_text().splitlines()
             if line and not line.startswith('#')]
    total = 0
    for _, group in groupby(cases, key=lambda case: case['group']):
        group = list(group)
        definition = group[0]
        pattern = definition['pattern']
        queries = [case['query'] for case in group
                   if len(case['assignments']) == 1 and case['intersection_plans'] == 0]
        commands = [{'find': 'rows', 'filter': query, 'hint': 'candidate',
                     'projection': {'_id': 1}, 'batchSize': first, 'limit': limit}
                    | ({'sort': sort} if sort else {})
                    for query, sort, first, limit in product(
                        queries, [None, pattern | {'_id': 1}, {'_id': 1}], [0, 1], [0, 2])]
        expected = None
        for address in reversed(addresses):
            with client(address) as connection:
                database = connection.secondary_assignments
                database.rows.insert_many(definition['documents'])
                database.rows.create_index(list(pattern.items()), name='candidate')
                actual = [trace(database, command, 2) for command in commands]
                compare(actual, expected, [(definition['group'], command) for command in commands])
                expected = actual
                connection.drop_database(database.name)
        total += len(commands)
    print('secondary_assignment_cases', total, 'passed', flush=True)
    return total


def secondary_assignment_mutations(addresses, client):
    cases = list(product([False, True], [1, -1], [1, -1], [0, 1],
                         ['move', 'reinsert', 'payload', 'new']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for nested, leading, trailing, first, action in cases:
                def document(identifier, values):
                    row = {'_id': identifier, 'group': 1, 'payload': identifier}
                    row.update({'a': [{'x': values, 'y': 1}, {'x': [2, 20], 'y': 0}]}
                               if nested else {'b': values})
                    return row
                database = connection.secondary_assignment_mutations
                arrays = [[1, 10], [2, 9], [3, 8], [1, 9], [0, 12], [1, 2, 11]]
                database.rows.insert_many([document(i, values) for i, values in enumerate(arrays)])
                pattern = [('group', leading)] + ([('a.x', trailing), ('a.y', -trailing)]
                                                   if nested else [('b', trailing)])
                database.rows.create_index(pattern, name='candidate')
                query = {'group': 1} | ({'a': {'$elemMatch': {'x': {'$lt': 2, '$gt': 8}, 'y': 1}}}
                                        if nested else {'b': {'$lt': 2, '$gt': 8}})
                command = {'find': 'rows', 'filter': query, 'hint': 'candidate', 'batchSize': first}
                if address == addresses[-1]:
                    planner = database.command({'explain': command})['queryPlanner']
                    assert not planner['rejectedPlans'], planner
                cursor = database.command(command)['cursor']
                result = [(bool(cursor['id']), cursor['firstBatch'])]
                if action == 'move':
                    replacement = document(3, [0, 11])
                    database.rows.replace_one({'_id': 3}, replacement)
                elif action == 'reinsert':
                    database.rows.delete_one({'_id': 0})
                    database.rows.insert_one(document(0, [1, 12]))
                elif action == 'payload':
                    database.rows.update_one({'_id': 5}, {'$set': {'payload': 42}})
                else:
                    database.rows.insert_one(document(20, [0, 10]))
                while cursor['id']:
                    cursor = database.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 1})['cursor']
                    result.append((bool(cursor['id']), cursor['nextBatch']))
                actual.append(result)
                connection.drop_database(database.name)
            compare(actual, expected, cases)
            expected = actual
    print('secondary_assignment_mutations', len(cases), 'passed', flush=True)
    return len(cases)
