"""Compound bounds and array-element correlation against pinned MongoDB."""
from itertools import product
from aggregate_cases import compare
from cursor_batch_cases import trace
from secondary_hint_cases import observe


def compound_data():
    return [
        [{'a': i % 3, 'b': (i * 7) % 5} for i in range(12)],
        [{'a': [i % 3, i % 3 + 4], 'b': (i * 7) % 5} for i in range(12)],
        [{'a': [{'x': i % 3, 'y': (i * 7) % 5},
                {'x': i % 3 + 4, 'y': 4 - (i * 7) % 5}]} for i in range(12)],
    ]


def secondary_compound_ranges(addresses, client):
    total = 0
    for dataset, docs in enumerate(compound_data()):
        first, second = ('a.x', 'a.y') if dataset == 2 else ('a', 'b')
        queries = [{first: a, second: b} for a, b in product(
            [1, {'$gte': 1}, {'$in': [0, 2]}, {'$ne': 1}],
            [2, {'$gte': 2}, {'$in': [1, 3]}, {'$ne': 2}])]
        queries.append({second: {'$gte': 2}})
        if dataset == 2:
            queries += [{'a': {'$elemMatch': {'x': a, 'y': b}}} for a, b in product(
                [1, {'$gte': 1}, {'$in': [0, 2]}], [2, {'$gte': 2}, {'$in': [1, 3]}])]
        for a_direction, b_direction in product([1, -1], [1, -1]):
            expected = None
            pattern = [(first, a_direction), (second, b_direction)]
            for address in reversed(addresses):
                with client(address) as connection:
                    database = connection.secondary_compound_range
                    database.rows.insert_many([{'_id': i} | doc for i, doc in enumerate(docs)])
                    database.rows.create_index(pattern, name='candidate')
                    commands = [{'find': 'rows', 'hint': 'candidate', 'filter': query,
                                 'batchSize': batch, 'projection': {'_id': 1}}
                                for query, batch in product(queries, [0, 1, 3])]
                    actual = [trace(database, command, 2) for command in commands]
                    compare(actual, expected, [(dataset, pattern, command) for command in commands])
                    expected = actual
                    connection.drop_database(database.name)
            total += len(commands)
    print('secondary_compound_ranges', total, 'passed', flush=True)
    return total


def secondary_compound_scopes(addresses, client):
    base = [
        [{'x': 0, 'y': 9}, {'x': 4, 'y': 1}],
        [{'x': 4, 'y': 9}],
        [{'x': 2, 'y': 3}, {'x': 6, 'y': 0}],
        [{'x': 1, 'y': 8}, {'x': 5, 'y': 2}],
        [{'x': 7, 'y': 7}], [],
    ]
    configurations = [
        ('a', [value for value in base]),
        ('a.b', [{'b': value} for value in base]),
        ('a.b', [[{'b': value}, {'b': [{'x': 0, 'y': 0}]}] for value in base]),
    ]
    total = 0
    for dataset, (path, data) in enumerate(configurations):
        first, second = path + '.x', path + '.y'
        queries = [
            {first: {'$gte': 4}, second: {'$gte': 8}},
            {path: {'$elemMatch': {'x': {'$gte': 4}, 'y': {'$gte': 8}}}},
            {'$and': [{path: {'$elemMatch': {'x': {'$gte': 4}}}},
                      {path: {'$elemMatch': {'y': {'$gte': 8}}}}]},
            {path: {'$elemMatch': {'$and': [{'x': {'$gte': 2}}, {'x': {'$lte': 5}}, {'y': {'$gte': 2}}]}}},
            {path: {'$elemMatch': {'x': {'$ne': None}, 'y': {'$gte': 2}}}},
            {path: {'$elemMatch': {'x': {'$in': [2, 4, 6]}, 'y': {'$in': [1, 3, 9]}}}},
            {path: {'$elemMatch': {'$or': [{'x': 4}, {'x': 7}], 'y': {'$gte': 1}}}},
        ]
        if path == 'a.b':
            queries += [{'a': {'$elemMatch': {'b': {'$elemMatch': {'x': {'$gte': 4}, 'y': {'$gte': 8}}}}}},
                        {'$and': [{'a': {'$elemMatch': {'b': {'$elemMatch': {'x': {'$gte': 4}}}}}},
                                  {'a': {'$elemMatch': {'b': {'$elemMatch': {'y': {'$gte': 8}}}}}}]}]
        for direction in [1, -1]:
            expected = None
            for address in reversed(addresses):
                with client(address) as connection:
                    database = connection.secondary_compound_scope
                    database.rows.insert_many([{'_id': i, 'a': value} for i, value in enumerate(data)])
                    database.rows.create_index([(first, direction), (second, -direction)], name='candidate')
                    commands = [{'find': 'rows', 'hint': 'candidate', 'filter': query, 'batchSize': 1}
                                for query in queries]
                    actual = [observe(database, command) for command in commands]
                    compare(actual, expected, [(dataset, direction, command) for command in commands])
                    expected = actual
                    connection.drop_database(database.name)
            total += len(queries)
    print('secondary_compound_scopes', total, 'passed', flush=True)
    return total


def secondary_compound_sorts(addresses, client):
    total = 0
    predicates = [{'a': 1}, {'a': {'$in': [0, 2]}}, {'a': {'$gte': 1}},
                  {'a': 1, 'b': {'$gte': 95}}, {'a': {'$elemMatch': {'$eq': 1}}},
                  {'a': 1, 'b': 96}, {'a': 1, 'b': {'$gt': 99, '$lt': 95}}, {}]
    sorts = [{'b': 1}, {'b': -1}, {'a': 1, 'b': 1}, {'a': -1, 'b': 1}, {'c': 1}]
    for multikey, a_direction, b_direction in product([False, True], [1, -1], [1, -1]):
        expected = None
        for address in reversed(addresses):
            with client(address) as connection:
                database = connection.secondary_compound_sort
                database.rows.insert_many([{'_id': i, 'a': [i % 3, i % 3 + 4] if multikey else i % 3,
                                            'b': 100 - i, 'c': -i} for i in range(10)])
                database.rows.create_index([('a', a_direction), ('b', b_direction), ('c', -1)], name='candidate')
                commands = [{'find': 'rows', 'hint': 'candidate', 'filter': query, 'sort': sort,
                             'batchSize': first, 'limit': limit, 'projection': {'_id': 1}}
                            for query, sort, first, limit in product(predicates, sorts, [0, 1], [0, 2])]
                actual = [trace(database, command, 2) for command in commands]
                compare(actual, expected, [(multikey, a_direction, b_direction, command) for command in commands])
                expected = actual
                connection.drop_database(database.name)
        total += len(commands)
    print('secondary_compound_sorts', total, 'passed', flush=True)
    return total


def secondary_compound_mutations(addresses, client):
    cases = list(product([False, True], [1, -1], [0, 1], ['move', 'array', 'reinsert', 'new']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for multikey, direction, first, action in cases:
                database = connection.secondary_compound_mutation
                database.rows.insert_many([{'_id': i, 'a': 1, 'b': [i, i + 5] if multikey else i} for i in range(6)])
                database.rows.create_index([('a', 1), ('b', direction)], name='candidate')
                cursor = database.command({'find': 'rows', 'filter': {'a': 1, 'b': {'$gte': 2}},
                                           'hint': 'candidate', 'batchSize': first})['cursor']
                result = [(bool(cursor['id']), cursor['firstBatch'])]
                if action == 'new':
                    database.rows.insert_one({'_id': 20, 'a': 1, 'b': [1, 7, 9]})
                elif action == 'reinsert':
                    database.rows.delete_one({'_id': 2})
                    database.rows.insert_one({'_id': 2, 'a': 1, 'b': [1, 7, 9]})
                else:
                    database.rows.update_one({'_id': 2}, {'$set': {'b': [1, 7, 9] if action == 'array' else 7}})
                while cursor['id']:
                    cursor = database.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 1})['cursor']
                    result.append((bool(cursor['id']), cursor['nextBatch']))
                actual.append(result)
                connection.drop_database(database.name)
            compare(actual, expected, cases)
            expected = actual
    print('secondary_compound_mutations', len(cases), 'passed', flush=True)
    return len(cases)


def secondary_merge_lifetimes(addresses, client):
    cases = list(product([False, True], [1, -1], [0, 1],
                         ['move_sort', 'move_prefix', 'replace', 'delete', 'residual', 'project', 'drop']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for multikey, direction, first, action in cases:
                database = connection.secondary_merge_lifetime
                database.rows.insert_many([{'_id': i, 'a': [i % 2, 2] if multikey else i % 2,
                                            'b': i, 'flag': True, 'payload': i} for i in range(6)])
                database.rows.create_index([('a', 1), ('b', 1)], name='candidate')
                query = {'a': {'$in': [0, 1]}}
                if action == 'residual': query['flag'] = True
                projection = {'_id': 1, 'payload': 1} if action == 'project' else {}
                cursor = database.command({'find': 'rows', 'filter': query, 'hint': 'candidate',
                                           'sort': {'b': direction}, 'batchSize': first,
                                           'projection': projection})['cursor']
                result = [(bool(cursor['id']), cursor['firstBatch'])]
                # With batch1, this is the other branch's prefetched head.
                target = 1 if direction == 1 else 4
                if action in ['replace', 'delete']:
                    database.rows.delete_one({'_id': target})
                    if action == 'replace':
                        database.rows.insert_one({'_id': target, 'a': target % 2, 'b': target, 'flag': True, 'payload': 99})
                elif action == 'drop':
                    database.rows.drop_index('candidate')
                else:
                    change = {'move_sort': {'b': 20}, 'move_prefix': {'a': 9},
                              'residual': {'flag': False}, 'project': {'payload': 99}}[action]
                    database.rows.update_one({'_id': target}, {'$set': change})
                from pymongo.errors import OperationFailure
                while cursor['id']:
                    try:
                        cursor = database.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 1})['cursor']
                    except OperationFailure as error:
                        result.append(('error', error.code, error.details.get('codeName')))
                        break
                    result.append((bool(cursor['id']), cursor['nextBatch']))
                actual.append(result)
                connection.drop_database(database.name)
            compare(actual, expected, cases)
            expected = actual
    print('secondary_merge_lifetimes', len(cases), 'passed', flush=True)
    return len(cases)


def secondary_compound_typed_keys(addresses, client):
    from identifier_range_cases import fixtures
    from secondary_range_cases import rename
    from bson import Regex, Decimal128
    values, source = fixtures()
    values += [Regex('a'), Decimal128('0.1'), 'a\x00b', [], [0, 5], [-2, 2], [None, 2], [[0]]]
    queries = [rename(query, 'b') for query in source if list(query) == ['_id']]
    total = 0
    for a_direction, b_direction in product([1, -1], [1, -1]):
        expected = None
        for address in reversed(addresses):
            with client(address) as connection:
                database = connection.secondary_compound_types
                database.rows.insert_many([{'_id': i, 'a': 1, 'b': value, 'c': -i} for i, value in enumerate(values)]
                                          + [{'_id': 999, 'a': 1, 'c': -999}])
                database.rows.create_index([('a', a_direction), ('b', b_direction), ('c', -1)], name='candidate')
                commands = [{'find': 'rows', 'hint': 'candidate', 'filter': {'a': 1} | query,
                             'batchSize': first, 'projection': {'_id': 1}}
                            for query, first in product(queries, [0, 1])]
                actual = [trace(database, command, 2) for command in commands]
                compare(actual, expected, [(a_direction, b_direction, command) for command in commands])
                expected = actual
                connection.drop_database(database.name)
        total += len(commands)
    print('secondary_compound_typed_keys', total, 'passed', flush=True)
    return total


def secondary_merge_boundaries(addresses, client):
    cases = list(product([(1, 199), (1, 200), (1, 201), (10, 20), (10, 21)], [1, -1], [0, 1], [0, 2]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            database = connection.secondary_merge_boundaries
            database.rows.insert_many([{'_id': i, 'a': i % 10, 'b': i % 21, 'c': -i} for i in range(40)])
            database.rows.create_index([('a', 1), ('b', 1), ('c', 1)], name='candidate')
            commands = []
            for (a_count, b_count), direction, first, limit in cases:
                query = {'a': {'$in': list(range(a_count))}, 'b': {'$in': list(range(b_count))}}
                commands.append({'find': 'rows', 'hint': 'candidate', 'filter': query,
                                 'sort': {'c': direction}, 'batchSize': first, 'limit': limit})
            actual = [trace(database, command, 2) for command in commands]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(database.name)
    print('secondary_merge_boundaries', len(cases), 'passed', flush=True)
    return len(cases)


def secondary_compound_large_keys(addresses, client):
    # Repeating this prefix across 20 scans exceeds the concatenated-bound
    # budget; partial tree entries must still reconstruct exact compound keys.
    prefix = 'a\x00' * (128 * 1024)
    suffix = 'b' * (128 * 1024)
    total = 0
    for a_direction, c_direction in product([1, -1], [1, -1]):
        expected = None
        for address in reversed(addresses):
            with client(address) as connection:
                database = connection.secondary_compound_large
                database.rows.insert_many([
                    {'_id': i, 'a': prefix, 'b': i % 20, 'c': suffix + f'{40-i:02}'}
                    for i in range(40)])
                database.rows.create_index([('a', a_direction), ('b', 1), ('c', c_direction)], name='candidate')
                queries = [{'a': prefix, 'b': {'$in': list(range(20))}},
                           {'a': prefix, 'b': 1, 'c': {'$gte': suffix + '10'}}]
                commands = [{'find': 'rows', 'hint': 'candidate', 'filter': query,
                             'sort': {'c': direction}, 'batchSize': first, 'projection': {'_id': 1}}
                            for query, direction, first in product(queries, [1, -1], [0, 1])]
                actual = [trace(database, command, 7) for command in commands]
                compare(actual, expected, [(a_direction, c_direction, i) for i in range(len(commands))])
                expected = actual
                connection.drop_database(database.name)
        total += len(commands)
    print('secondary_compound_large_keys', total, 'passed', flush=True)
    return total


def secondary_merge_typed_sort(addresses, client):
    from identifier_range_cases import fixtures
    from bson import Regex, Decimal128
    values, _ = fixtures()
    values += [Regex('a'), Decimal128('0.1'), 'a\x00b']
    total = 0
    for a_direction, b_direction in product([1, -1], [1, -1]):
        expected = None
        for address in reversed(addresses):
            with client(address) as connection:
                database = connection.secondary_merge_types
                database.rows.insert_many([
                    {'_id': 2 * i + a, 'a': a, 'b': value, 'c': 2 * i + a}
                    for i, value in enumerate(values) for a in [0, 1]])
                database.rows.create_index([('a', a_direction), ('b', b_direction), ('c', -b_direction)], name='candidate')
                commands = [{'find': 'rows', 'hint': 'candidate', 'filter': {'a': {'$in': [0, 1]}},
                             'sort': {'b': direction, 'c': -direction},
                             'batchSize': first, 'projection': {'_id': 1}}
                            for direction, first in product([1, -1], [0, 1])]
                actual = [trace(database, command, 3) for command in commands]
                compare(actual, expected, [(a_direction, b_direction, command) for command in commands])
                expected = actual
                connection.drop_database(database.name)
        total += len(commands)
    print('secondary_merge_typed_sort', total, 'passed', flush=True)
    return total
