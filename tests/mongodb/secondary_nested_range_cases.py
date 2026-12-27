"""Array boundaries and missing dotted paths in secondary range scans."""
from itertools import product
from aggregate_cases import compare
from secondary_hint_cases import observe


def secondary_nested_ranges(addresses, client):
    datasets = [
        [1, 5, 9, None, [], [1, 10], [3, 8], [5]],
        [1, 5, 9, None, [], [1, 10], [3, 8], [5], [[1, 10]], [[3, 8]], [None, 1]],
        [{'x': 1}, {'x': 5}, {'x': [1, 10]}, [{'x': 1}, {'x': 10}],
         [{'x': 3}, {'x': 8}], {}, []],
    ]
    predicates = [
        {'$gt': 4}, {'$lt': 8}, {'$ne': None}, {'$eq': None}, {'$exists': False},
        {'$nin': [None, []]}, {'$nin': [None, 0]}, {'$ne': [1, 10]}, {'$not': {'$gt': 4}},
        {'$elemMatch': {'$gt': 4, '$lt': 9}}, {'$elemMatch': {'$gt': 8, '$lt': 2}},
        {'$elemMatch': {'$ne': None}}, {'$elemMatch': {'$in': [1, 5]}},
        {'$elemMatch': {'$not': {'$gt': 4}}}, {'$elemMatch': {'$eq': [1, 10]}},
        {'$elemMatch': {'$gt': [1], '$lt': [8]}},
        {'$in': [1, 5, None]}, {'$eq': []}, {'$type': 'array'}, {'$type': 'null'},
    ]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual, labels = [], []
            for index, field, direction in product(range(len(datasets)), ['a', 'a.x'], [1, -1]):
                database = connection.secondary_nested_range
                database.rows.insert_many([{'_id': i, 'a': value} for i, value in enumerate(datasets[index])]
                                          + [{'_id': 99}])
                database.rows.create_index([(field, direction)], name='candidate')
                for predicate in predicates:
                    command = {'find': 'rows', 'hint': 'candidate', 'filter': {field: predicate}, 'batchSize': 1}
                    actual.append(observe(database, command))
                    labels.append((index, field, direction, predicate))
                connection.drop_database(database.name)
            compare(actual, expected, labels)
            expected = actual
    print('secondary_nested_ranges', len(expected), 'passed', flush=True)
    return len(expected)


def secondary_streaming_ranges(addresses, client):
    from bson import MinKey, MaxKey
    from cursor_batch_cases import trace
    predicates = [{'$gt': 4}, {'$lt': 8}, {'$ne': MinKey()}, {'$ne': MaxKey()},
                  {'$ne': 0}, {'$gte': MinKey()}, {'$lte': MaxKey()},
                  {'$in': [1, 5, 8]}, {'$eq': [1, 10]}, {'$elemMatch': {'$gt': 4, '$lt': 9}}]
    patterns = [{'a': 1}, {'a': -1}, {'a': 1, 'b': -1}, {'a': -1, 'b': 1}]
    total = 0
    for pattern in patterns:
        expected = None
        for address in reversed(addresses):
            with client(address) as connection:
                database = connection.secondary_streaming_range
                # Distinct array minima and maxima make both sort directions
                # deterministic without forcing an extra sort component.
                database.rows.insert_many([{'_id': i, 'a': value, 'b': -i} for i, value in enumerate(
                    [[1, 10], [5, 12], [3, 8], 0, None, [], 'apple', 'banana'])])
                database.rows.create_index(list(pattern.items()), name='candidate')
                cases = [{'find': 'rows', 'filter': {'a': predicate}, 'hint': 'candidate',
                          'sort': {'a': direction}, 'batchSize': first, 'limit': limit}
                         for predicate, direction, first, limit in product(predicates, [1, -1], [0, 1], [0, 2])]
                actual = [trace(database, command, 2) for command in cases]
                compare(actual, expected, cases)
                expected = actual
                connection.drop_database(database.name)
        total += len(cases)
    print('secondary_streaming_ranges', total, 'passed', flush=True)
    return total
