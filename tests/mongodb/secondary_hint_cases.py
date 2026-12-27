"""Explicit secondary hints, catalog identity and planned multikey behavior."""
from itertools import product
from bson import BSON
from pymongo.errors import OperationFailure
from sort_cases import drain


def observe(database, command):
    try:
        return [BSON.encode(row) for row in drain(database, command)]
    except OperationFailure as error:
        return {'code': error.code, 'codeName': error.details.get('codeName')}


def secondary_hint_cases(addresses, client):
    expected = None
    requests = list(product(['a', {'a': 1}, '_id_', {'a': 1, 'b': -1}, {'a': -1}, 'missing'],
                            [{}, {'a': {'$gte': 2}}, {'_id': 8}, {'a': {'$in': []}}],
                            [None, {'a': 1}, {'a': -1}, {'b': 1}, {'_id': 1}], [0, 1]))
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            commands = []
            for state in ['missing', 'ready', 'sparse', 'hidden', 'ambiguous']:
                database = connection[f'secondary_hint_{state}']
                if state != 'missing':
                    database.rows.insert_many([{'_id': 8, 'a': 2, 'b': 3}, {'_id': 2, 'a': 1, 'b': 4},
                                               {'_id': 6, 'a': [2, 4], 'b': 2}, {'_id': 4, 'b': 1}])
                    options = {state: True} if state in ['sparse', 'hidden'] else {}
                    database.rows.create_index([('a', 1)], name='a', **options)
                    database.rows.create_index([('a', 1), ('b', -1)], name='pair')
                    if state == 'ambiguous':
                        database.rows.create_index([('a', 1)], name='asparse', sparse=True)
                for hint, query, sort, batch in requests:
                    command = {'find': 'rows', 'hint': hint, 'filter': query, 'batchSize': batch}
                    if sort is not None:
                        command['sort'] = sort
                    commands.append((state, command))
                    actual.append(observe(database, command))
                connection.drop_database(database.name)
            if expected is not None:
                differences = [(commands[i], value, expected[i]) for i, value in enumerate(actual)
                               if value != expected[i]]
                assert not differences, differences
            expected = actual
    print('secondary_hints', len(expected), 'passed', flush=True)
    return len(expected)


def secondary_cursor_lifetimes(addresses, client):
    modes = [{'hint': 'a'}, {'hint': 'a', 'sort': {'a': 1}},
             {'hint': 'a', 'sort': {'b': 1}}, {'hint': '_id_'}, {'hint': {'$natural': 1}}]
    scenarios = list(product(modes, [0, 1], ['drop_used', 'drop_other', 'recreate']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for mode, batch, operation in scenarios:
                database = connection.secondary_lifetime
                database.rows.insert_many([{'_id': i, 'a': i, 'b': -i} for i in range(6)])
                database.rows.create_index([('a', 1)], name='a')
                database.rows.create_index([('b', 1)], name='b')
                cursor = database.command({'find': 'rows', 'batchSize': batch} | mode)['cursor']
                result = [[BSON.encode(row) for row in cursor['firstBatch']], bool(cursor['id'])]
                database.rows.drop_index('b' if operation == 'drop_other' else 'a')
                if operation == 'recreate':
                    database.rows.create_index([('a', 1)], name='a')
                for attempt in range(2):
                    try:
                        next_cursor = database.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 2})['cursor']
                        result.append(([BSON.encode(row) for row in next_cursor['nextBatch']], bool(next_cursor['id'])))
                    except OperationFailure as error:
                        result.append((error.code, error.details.get('codeName')))
                actual.append(result)
                connection.drop_database(database.name)
            if expected is not None:
                differences = [(scenarios[i], value, expected[i]) for i, value in enumerate(actual)
                               if value != expected[i]]
                assert not differences, differences
            expected = actual
    print('secondary_cursor_lifetimes', len(expected), 'passed', flush=True)
    return len(expected)


def secondary_cursor_mutations(addresses, client):
    scenarios = list(product([False, True], [0, 1], ['move', 'array', 'reinsert']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for multikey, batch, mutation in scenarios:
                database = connection.secondary_mutation
                database.rows.insert_many([{'_id': i, 'a': [i] if multikey else i} for i in [1, 2, 3]])
                database.rows.create_index([('a', 1)], name='a')
                cursor = database.command({'find': 'rows', 'hint': 'a', 'batchSize': batch})['cursor']
                result = [[BSON.encode(row) for row in cursor['firstBatch']]]
                if mutation == 'reinsert':
                    database.rows.delete_one({'_id': 1})
                    database.rows.insert_one({'_id': 1, 'a': 5})
                else:
                    database.rows.update_one({'_id': 1}, {'$set': {'a': [5, 6] if mutation == 'array' else 5}})
                rest = []
                while cursor['id']:
                    cursor = database.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 2})['cursor']
                    rest.extend(BSON.encode(row) for row in cursor['nextBatch'])
                result.append(rest)
                actual.append(result)
                connection.drop_database(database.name)
            if expected is not None:
                differences = [(scenarios[i], value, expected[i]) for i, value in enumerate(actual)
                               if value != expected[i]]
                assert not differences, differences
            expected = actual
    print('secondary_cursor_mutations', len(expected), 'passed', flush=True)
    return len(expected)


def secondary_cursor_batches(addresses, client):
    expected = None
    cases = list(product([False, True], [1, -1], [None, {'a': 1}, {'b': 1}],
                         [{}, {'a': {'$gte': 2}}], [0, 1], [0, 2], [0, 1, 2], [False, True]))
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for multikey, direction in product([False, True], [1, -1]):
                database = connection[f'secondary_batches_{multikey}_{direction}']
                database.rows.insert_many([{'_id': i, 'a': [i, i + 1] if multikey else i, 'b': -i}
                                           for i in range(1, 7)])
                database.rows.create_index([('a', direction)], name='a')
                for _, _, sort, query, skip, limit, batch, single in [case for case in cases if case[:2] == (multikey, direction)]:
                    command = {'find': 'rows', 'hint': 'a', 'filter': query, 'projection': {'_id': 1},
                               'skip': skip, 'limit': limit, 'batchSize': batch, 'singleBatch': single}
                    if sort is not None:
                        command['sort'] = sort
                    cursor = database.command(command)['cursor']
                    result = [(tuple(row['_id'] for row in cursor['firstBatch']), bool(cursor['id']))]
                    while cursor['id']:
                        cursor = database.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 2})['cursor']
                        result.append((tuple(row['_id'] for row in cursor['nextBatch']), bool(cursor['id'])))
                    actual.append(result)
                connection.drop_database(database.name)
            if expected is not None:
                differences = [(cases[i], value, expected[i]) for i, value in enumerate(actual)
                               if value != expected[i]]
                assert not differences, differences
            expected = actual
    print('secondary_cursor_batches', len(expected), 'passed', flush=True)
    return len(expected)


def secondary_cursor_resources(addresses, client):
    expected = None
    scenarios = list(product([False, True], [False, True], [False, True]))
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for multikey, blocking, project in scenarios:
                database = connection.secondary_resources
                database.rows.insert_many([{'_id': i, 'a': [i, i + 4] if multikey else i,
                                            'b': -i, 'phase': 0, 'payload': 'x' * (9 * 1024 * 1024)}
                                           for i in range(1, 5)])
                database.rows.create_index([('a', 1)], name='a')
                command = {'find': 'rows', 'hint': 'a', 'batchSize': 10}
                if blocking:
                    command['sort'] = {'b': 1}
                if project:
                    command['projection'] = {'_id': 1, 'phase': 1}
                cursor = database.command(command)['cursor']
                assert len(cursor['firstBatch']) == (4 if project else 1)
                shape = lambda rows: tuple((row['_id'], row['phase'], len(row.get('payload', ''))) for row in rows)
                result = [(shape(cursor['firstBatch']), bool(cursor['id']))]
                database.rows.update_many({}, {'$set': {'payload': 'changed', 'phase': 1}})
                while cursor['id']:
                    cursor = database.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 10})['cursor']
                    result.append((shape(cursor['nextBatch']), bool(cursor['id'])))
                assert sorted(row[0] for batch, _ in result for row in batch) == [1, 2, 3, 4]
                actual.append(result)
                connection.drop_database(database.name)
            if expected is not None:
                differences = [(scenarios[i], value, expected[i]) for i, value in enumerate(actual)
                               if value != expected[i]]
                assert not differences, differences
            expected = actual
    print('secondary_cursor_resources', len(expected), 'passed', flush=True)
    return len(expected)
