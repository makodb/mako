"""Hint fallback scans and leading predicates whose bounds cover all values."""
from itertools import product
from aggregate_cases import compare
from cursor_batch_cases import trace


def secondary_fallback_cases(addresses, client):
    queries = [{'b': 1}, {'b': {'$gt': 1}}, {'b': {'$in': [0, 2]}},
               {'b': {'$ne': 1}}, {'b': {'$exists': False}}, {'b': {'$type': 'array'}},
               {'a': {'$size': 2}, 'b': 1}, {'a': {'$bitsAllSet': 1}, 'b': {'$gt': 1}},
               {'a': {'$mod': [2, 0]}, 'b': 1}, {'a': {'$exists': False}, 'b': 1},
               {'a': {'$ne': None}, 'b': {'$gt': 1}}, {'a': {'$type': 'array'}, 'b': 1}]
    total = 0
    for dataset, a_direction, b_direction in product(range(3), [1, -1], [1, -1]):
        documents = [{'_id': i,
                      'a': [i // 2, i + 3] if dataset == 1 else i // 2,
                      'b': [i % 3, 9 - i % 4] if dataset == 2 else i % 3}
                     for i in range(12)]
        documents += [{'_id': 40, 'b': 1}, {'_id': 41, 'a': None, 'b': 2}, {'_id': 42}]
        pattern = {'a': a_direction, 'b': b_direction, '_id': 1}
        commands = [{'find': 'rows', 'hint': 'candidate', 'filter': query,
                     'batchSize': first, 'limit': limit, 'projection': {'_id': 1}}
                    | ({'sort': sort} if sort else {})
                    for query, sort, first, limit in product(queries, [None, pattern, {'b': 1, '_id': 1}], [0, 1], [0, 2])]
        expected = None
        for address in reversed(addresses):
            with client(address) as connection:
                database = connection.secondary_fallback
                database.rows.insert_many(documents)
                database.rows.create_index(list(pattern.items()), name='candidate')
                actual = [trace(database, command, 2) for command in commands]
                compare(actual, expected, [(dataset, pattern, command) for command in commands])
                expected = actual
                connection.drop_database(database.name)
        total += len(commands)
    # All sorted values and projected rows are identical. This checks limit/EOF
    # timing without imposing an order on MongoDB's unspecified equal-key ties.
    for a_direction, b_direction in product([1, -1], [1, -1]):
        expected = None
        for address in reversed(addresses):
            with client(address) as connection:
                database = connection.secondary_fallback_ties
                database.rows.insert_many([{'_id': i, 'a': i, 'b': 1} for i in range(6)])
                database.rows.create_index([('a', a_direction), ('b', b_direction)], name='candidate')
                commands = [{'find': 'rows', 'filter': {'b': 1}, 'hint': 'candidate', 'sort': {'b': 1},
                             'projection': {'_id': 0, 'b': 1}, 'batchSize': first, 'limit': limit}
                            for first, limit in product([0, 1], [0, 2])]
                actual = [trace(database, command, 2) for command in commands]
                compare(actual, expected, commands)
                expected = actual
                connection.drop_database(database.name)
        total += len(commands)
    print('secondary_fallback_cases', total, 'passed', flush=True)
    return total


def secondary_fallback_scopes(addresses, client):
    documents = [{'_id': i, 'a': [{'b': [i % 4, i + 5], 'c': i % 3},
                                 {'b': 9 - i, 'c': 2 - i % 3}]}
                 for i in range(8)]
    documents += [{'_id': 20, 'a': [{'c': 1}, {'b': None, 'c': 2}]},
                  {'_id': 21, 'a': [{'b': [], 'c': 1}]}, {'_id': 22}]
    queries = []
    for leading in [{'$exists': True}, {'$type': 'array'}, {'$size': 2}, {'$bitsAllSet': 1}]:
        queries += [{'a': {'$elemMatch': {'b': leading, 'c': 1}}},
                    {'a.b': leading, 'a.c': 1}]
    total = 0
    for a_direction, b_direction in product([1, -1], [1, -1]):
        pattern = {'a.b': a_direction, 'a.c': b_direction, '_id': 1}
        commands = [{'find': 'rows', 'hint': 'candidate', 'filter': query,
                     'batchSize': first, 'limit': limit, 'projection': {'_id': 1}}
                    | ({'sort': sort} if sort else {})
                    for query, sort, first, limit in product(
                        queries, [None, pattern, {'a.c': 1, '_id': 1}], [0, 1], [0, 2])]
        expected = None
        for address in reversed(addresses):
            with client(address) as connection:
                database = connection.secondary_fallback_scopes
                database.rows.insert_many(documents)
                database.rows.create_index(list(pattern.items()), name='candidate')
                actual = [trace(database, command, 2) for command in commands]
                compare(actual, expected, [(pattern, command) for command in commands])
                expected = actual
                connection.drop_database(database.name)
        total += len(commands)
    print('secondary_fallback_scopes', total, 'passed', flush=True)
    return total
