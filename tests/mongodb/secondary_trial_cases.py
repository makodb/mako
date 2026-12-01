"""Secondary FETCH/IXSCAN trial ordering, cardinality, and owned result lifetimes."""
from itertools import groupby, product
from pathlib import Path

from bson import BSON, Decimal128, Int64, ObjectId, Timestamp
from aggregate_cases import compare
from cursor_batch_cases import trace


def trial_fixture_cases():
    path = Path(__file__).resolve().parents[2] / 'crates/mako-mongodb/tests/fixtures/secondary_assignments.hex'
    cases = [BSON(bytes.fromhex(line)).decode() for line in path.read_text().splitlines()
             if line and not line.startswith('#')]
    allowed = {'$and', '$eq', '$lt', '$lte', '$gt', '$gte', '$in', '$all', '$elemMatch', '$size', '$exists'}
    def eligible(value):
        if isinstance(value, dict):
            return all((not key.startswith('$') or key in allowed) and eligible(child)
                       for key, child in value.items())
        if isinstance(value, list):
            return all(eligible(child) for child in value)
        return value is not None
    def single_point(field):
        return len(field) == 1 and field[0][0] == field[0][1]
    return [case for case in cases if eligible(case['query']) and len(case['assignments']) > 1
            and not case['intersection_plans'] and all(all(fields) and not all(map(single_point, fields))
                                                      for fields in case['assignments'])]


def secondary_trial_cases(addresses, client):
    total = 0
    for _, group in groupby(trial_fixture_cases(), key=lambda case: case['group']):
        group = list(group)
        definition = group[0]
        commands = [{'find': 'rows', 'filter': case['query'], 'hint': 'candidate',
                     'projection': {'_id': 1}, 'batchSize': first, 'skip': skip, 'limit': limit}
                    for case, first, skip, limit in product(group, [0, 1, 100], [0, 1], [0, 2])]
        expected = None
        for address in reversed(addresses):
            with client(address) as connection:
                database = connection.secondary_trials
                database.rows.insert_many(definition['documents'])
                database.rows.create_index(list(definition['pattern'].items()), name='candidate')
                actual = [trace(database, command, 2) for command in commands]
                compare(actual, expected, [(definition['group'], command) for command in commands])
                expected = actual
                connection.drop_database(database.name)
        total += len(commands)
    print('secondary_trial_cases', total, 'passed', flush=True)
    return total


def secondary_trial_lifetimes(addresses, client):
    cases = list(product([None, [1, 3], [8, 10]], [False, True], [0, 1], [0, 1], [0, 2]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for extra, trial, first, skip, limit in cases:
                database = connection.secondary_trial_lifetimes
                arrays = [[1, 10], [2, 9], [3, 8], [1, 9], [0, 12], [1, 2, 11]]
                if extra: arrays += [extra] * 40
                database.rows.insert_many([{'_id': i, 'a': value, 'payload': 'before'} for i, value in enumerate(arrays)])
                database.rows.create_index('a', name='candidate')
                query = {'a': {'$gt': 8, '$lt': 2}} if trial else {'a': {'$lt': 2, '$size': 2}}
                command = {'find': 'rows', 'filter': query, 'hint': 'candidate',
                           'projection': {'_id': 1, 'payload': 1}, 'batchSize': first, 'skip': skip, 'limit': limit}
                cursor = database.command(command)['cursor']
                batches = [(bool(cursor['id']), cursor['firstBatch'])]
                database.rows.update_many({}, {'$set': {'payload': 'after'}})
                database.rows.delete_one({'_id': 0})
                while cursor['id']:
                    cursor = database.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 2})['cursor']
                    batches.append((bool(cursor['id']), cursor['nextBatch']))
                actual.append(batches)
                connection.drop_database(database.name)
            compare(actual, expected, cases)
            expected = actual
    print('secondary_trial_lifetimes', len(cases), 'passed', flush=True)
    return len(cases)


def typed_trial_definitions():
    from datetime import datetime, timedelta
    numbers = list(range(10))
    values = [numbers, list(map(float, numbers)), list(map(Int64, numbers)),
              [Decimal128(str(i)) for i in numbers],
              [str(i) for i in numbers],
              [datetime(2000, 1, 1) + timedelta(days=i) for i in numbers],
              [ObjectId(i.to_bytes(12, 'big')) for i in numbers],
              [Timestamp(i, 0) for i in numbers], [{'x': i} for i in numbers]]
    for kind, direction, trailing in product(range(len(values)), [1, -1], [1, -1]):
        value = values[kind]
        documents = [{'_id': i, 'a': [value[i % 10], value[(3*i + 2) % 10]], 'b': i % 4}
                     for i in range(28)]
        queries = [
            {'$and': [{'a': {'$elemMatch': {'$gt': value[2], '$lt': value[8]}}}, {'a': {'$gte': value[4]}}]},
            {'$and': [{'a': {'$elemMatch': {'$gte': value[2], '$lte': value[8]}}},
                      {'a': {'$elemMatch': {'$gte': value[1], '$lte': value[6]}}}]},
            {'a': {'$in': [value[1], value[6]], '$gt': value[3]}},
        ]
        if kind == 0:
            queries += [{'$and': [{'a': {'$elemMatch': {'$gt': 2, '$lt': 8.0}}}, {'a': {'$gte': 4}}]},
                        {'$and': [{'a': {'$elemMatch': {'$gt': 2.0, '$lt': 8.0}}}, {'a': {'$gte': 4}}]}]
        yield {'group': (kind, direction, trailing), 'documents': documents,
               'pattern': {'a': direction, 'b': trailing}, 'queries': queries}


def secondary_trial_types(addresses, client):
    total = 0
    for definition in typed_trial_definitions():
        commands = [{'find': 'rows', 'filter': query, 'hint': 'candidate', 'projection': {'_id': 1},
                     'batchSize': first, 'skip': skip, 'limit': limit}
                    for query, first, skip, limit in product(definition['queries'], [0, 1], [0, 1], [0, 2])]
        expected = None
        for address in reversed(addresses):
            with client(address) as connection:
                database = connection.secondary_trial_types
                database.rows.insert_many(definition['documents'])
                database.rows.create_index(list(definition['pattern'].items()), name='candidate')
                actual = [trace(database, command, 3) for command in commands]
                compare(actual, expected, [(definition['group'], command) for command in commands])
                expected = actual
                connection.drop_database(database.name)
        total += len(commands)
    print('secondary_trial_types', total, 'passed', flush=True)
    return total


def secondary_trial_continuations(addresses, client):
    cases = list(product([1, -1], [0, 1], [0, 1, 110], [0, 2, 102], ['payload', 'move', 'reinsert']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for direction, first, skip, limit, action in cases:
                database = connection.secondary_trial_continuations
                arrays = [[1, 10], [0, 12], [1, 9], [0, 11]]
                database.rows.insert_many([{'_id': i, 'a': arrays[i % 4], 'b': i % 7, 'payload': 'before'}
                                           for i in range(240)])
                database.rows.create_index([('a', direction), ('b', -direction)], name='candidate')
                command = {'find': 'rows', 'filter': {'a': {'$lt': 2, '$gt': 8}}, 'hint': 'candidate',
                           'projection': {'_id': 1, 'payload': 1}, 'batchSize': first, 'skip': skip, 'limit': limit}
                cursor = database.command(command)['cursor']
                batches = [(bool(cursor['id']), cursor['firstBatch'])]
                if action == 'payload':
                    database.rows.update_many({}, {'$set': {'payload': 'after'}})
                elif action == 'move':
                    database.rows.update_many({'_id': {'$mod': [3, 0]}}, {'$set': {'a': [-1, 13], 'payload': 'moved'}})
                else:
                    database.rows.delete_many({'_id': {'$mod': [3, 0]}})
                    database.rows.insert_many([{'_id': i, 'a': [-1, 13], 'b': i % 7, 'payload': 'new'}
                                               for i in range(0, 240, 3)])
                while cursor['id']:
                    cursor = database.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 37})['cursor']
                    batches.append((bool(cursor['id']), cursor['nextBatch']))
                actual.append(batches)
                connection.drop_database(database.name)
            compare(actual, expected, cases)
            expected = actual
    print('secondary_trial_continuations', len(cases), 'passed', flush=True)
    return len(cases)


def secondary_trial_resources(addresses, client):
    from hashlib import sha256
    cases = list(product([1, -1], [0, 1]))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=120000) as connection:
            actual = []
            for direction, first in cases:
                database = connection.secondary_trial_resources
                arrays = [[1, 10], [0, 12], [1, 9], [0, 11]]
                payload = 'x' * (160 * 1024)
                database.rows.insert_many([{'_id': i, 'a': arrays[i % 4], 'b': i % 7, 'payload': payload}
                                           for i in range(140)])
                database.rows.create_index([('a', direction), ('b', -direction)], name='candidate')
                cursor = database.command({'find': 'rows', 'filter': {'a': {'$lt': 2, '$gt': 8}},
                                           'hint': 'candidate', 'batchSize': first})['cursor']
                def digest(cursor, field):
                    output = sha256()
                    for row in cursor[field]: output.update(BSON.encode(row))
                    return bool(cursor['id']), len(cursor[field]), output.hexdigest()
                batches = [digest(cursor, 'firstBatch')]
                database.rows.update_many({}, {'$set': {'payload': 'after'}})
                while cursor['id']:
                    cursor = database.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 1000})['cursor']
                    batches.append(digest(cursor, 'nextBatch'))
                actual.append(batches)
                connection.drop_database(database.name)
            compare(actual, expected, cases)
            expected = actual
    print('secondary_trial_resources', len(cases), 'passed', flush=True)
    return len(cases)


def secondary_trial_projection_errors(addresses, client):
    cases = list(product([1, -1], [0, 1], [0, 110, None]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for direction, first, bad in cases:
                database = connection.secondary_trial_projection_errors
                database.rows.insert_many([{'_id': i, 'a': [1, 10], 'b': i, 'operand': 'invalid' if i == bad else []}
                                           for i in range(140)])
                database.rows.create_index([('a', direction), ('b', direction)], name='candidate')
                command = {'find': 'rows', 'filter': {'a': {'$lt': 2, '$gt': 8}}, 'hint': 'candidate',
                           'batchSize': first, 'projection': {'value': {'$size': '$operand'}}}
                actual.append(trace(database, command, 20))
                connection.drop_database(database.name)
            compare(actual, expected, cases)
            expected = actual
    print('secondary_trial_projection_errors', len(cases), 'passed', flush=True)
    return len(cases)


def secondary_trial_sorts(addresses, client):
    from reference_secondary_assignments import scans
    total = 0
    for leading, trailing, extra in product([1, -1], [1, -1], [[1, 3], [8, 9]]):
        commands = [{'find': 'rows', 'filter': {'a': {'$all': [1, 9]}}, 'hint': 'candidate',
                     'sort': {'b': direction}, 'batchSize': first, 'skip': skip, 'limit': limit,
                     'projection': {'_id': 1}}
                    for direction, first, skip, limit in product([1, -1], [0, 1], [0, 1], [0, 2])]
        expected = None
        for address in reversed(addresses):
            with client(address) as connection:
                database = connection.secondary_trial_sorts
                arrays = [[1, 9], [1, 2, 9], [1, 8, 9], extra]
                database.rows.insert_many([{'_id': i, 'a': arrays[i % 4], 'b': (17*i) % 61}
                                           for i in range(60)])
                database.rows.create_index([('a', leading), ('b', trailing)], name='candidate')
                if address == addresses[-1]:
                    planner = database.command({'explain': commands[0]})['queryPlanner']
                    assert len(planner['rejectedPlans']) == 1, planner
                    for plan in [planner['winningPlan'], *planner['rejectedPlans']]:
                        assert len(scans(plan)) == 1, plan
                        assert "'stage': 'SORT'" not in repr(plan), plan
                actual = [trace(database, command, 7) for command in commands]
                compare(actual, expected, [(leading, trailing, extra, command) for command in commands])
                expected = actual
                connection.drop_database(database.name)
        total += len(commands)
    print('secondary_trial_sorts', total, 'passed', flush=True)
    return total
