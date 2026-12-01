"""Leading secondary bounds: typed endpoints, multikey keys and continuation."""
from itertools import product
from bson import Decimal128, Regex
from aggregate_cases import compare
from cursor_batch_cases import trace
from identifier_range_cases import fixtures
from secondary_hint_cases import observe


def rename(value, field):
    if isinstance(value, dict):
        return {field if key == '_id' else key: rename(child, field) for key, child in value.items()}
    if isinstance(value, list):
        return [rename(child, field) for child in value]
    return '$' + field if value == '$_id' else value


def secondary_typed_ranges(addresses, client):
    values, source = fixtures()
    values += [Regex('a'), Regex('^a'), Decimal128('0.1'), 'a\x00b']
    # Competing independent multikey predicates require candidate trials, which
    # are tracked separately. These cases isolate a single access condition.
    queries = [query for query in source if list(query) == ['_id']]
    queries += [{'_id': {'$elemMatch': predicate}} for predicate in [
        {'$gt': 0, '$lt': 3}, {'$gt': 5, '$lt': 0}, {'$eq': [0]},
        {'$ne': None}, {'$not': {'$gt': 0}}, {'$in': [0, 2]}]]
    patterns = [{'a': 1}, {'a': -1}, {'a': 1, 'b': -1}, {'a': -1, 'b': 1},
                {'a.x': 1}, {'a.x': -1}]
    total = 0
    failures = []
    for multikey, pattern in product([False, True], patterns):
        field = next(iter(pattern))
        data = values + ([[], [0, 5], [-2, 2], [None, 2], [[0]], [[1, 5]], ['a', 'b']] if multikey else [])
        documents = [{'_id': i, 'a': {'x': value} if field == 'a.x' else value, 'b': -i}
                     for i, value in enumerate(data)]
        documents.append({'_id': 999, 'b': -999})
        # Array minima/maxima introduce equal sort keys. Add a unique tie breaker
        # for deterministic comparison: MongoDB does not promise a stable sort.
        # https://www.mongodb.com/docs/v8.0/reference/method/cursor.sort/#sort-consistency
        sorts = [None, {field: 1, '_id': 1}, {field: -1, '_id': 1}] if multikey else [None, {field: 1}, {field: -1}]
        cases = list(product(range(len(queries)), sorts, [0, 1]))
        expected = None
        for address in reversed(addresses):
            with client(address) as connection:
                database = connection.secondary_typed_range
                database.rows.insert_many(documents)
                database.rows.create_index(list(pattern.items()), name='candidate')
                actual = []
                labels = []
                for index, sort, first in cases:
                    command = {'find': 'rows', 'filter': rename(queries[index], field),
                               'hint': 'candidate', 'batchSize': first, 'projection': {'_id': 1}}
                    if sort is not None:
                        command['sort'] = sort
                    actual.append(trace(database, command, 2))
                    labels.append((multikey, pattern, command))
                if expected is not None:
                    differences = [(label, got, wanted) for label, got, wanted in zip(labels, actual, expected)
                                   if got != wanted]
                    if differences:
                        print("secondary_typed_ranges differences", multikey, pattern, len(differences), [item[0] for item in differences[:3]], flush=True)
                        failures.extend(differences)
                expected = actual
                connection.drop_database(database.name)
        total += len(cases)
    assert not failures, (len(failures), failures[:12])
    print('secondary_typed_ranges', total, 'passed', flush=True)
    return total


def secondary_range_order(addresses, client):
    queries = [{'a': {'$gt': 4}}, {'a': {'$lt': 8}}, {'a': {'$in': [1, 5, None]}},
               {'$or': [{'a': 1}, {'a': 5}, {'a': None}]}, {'a': {'$eq': [1, 10]}},
               {'a': {'$elemMatch': {'$gt': 4, '$lt': 9}}}]
    total = 0
    for pattern, first in product([{'a': 1}, {'a': -1}, {'a': 1, 'b': -1}], [0, 1, 3]):
        expected = None
        for address in reversed(addresses):
            with client(address) as connection:
                database = connection.secondary_range_order
                database.rows.insert_many([{'_id': i, 'a': value, 'b': i} for i, value in enumerate(
                    [[1, 10], [5], [3, 8], 0, None, [], 'apple', 'banana'])] + [{'_id': 99}])
                database.rows.create_index(list(pattern.items()), name='candidate')
                commands = [{'find': 'rows', 'hint': 'candidate', 'filter': query, 'batchSize': first}
                            for query in queries]
                actual = [observe(database, command) for command in commands]
                compare(actual, expected, commands)
                expected = actual
                connection.drop_database(database.name)
        total += len(queries)
    print('secondary_range_order', total, 'passed', flush=True)
    return total


def secondary_range_mutations(addresses, client):
    predicates = [{'$gt': 4}, {'$lt': 8}, {'$in': [1, 5, 8, 10]}]
    cases = list(product([False, True], [1, -1], predicates, [0, 1],
                         ['move', 'array', 'reinsert', 'new']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for multikey, direction, predicate, first, operation in cases:
                database = connection.secondary_range_mutation
                values = [[1, 10], [5], [3, 8], [6]] if multikey else [1, 5, 3, 8]
                database.rows.insert_many([{'_id': i, 'a': value} for i, value in enumerate(values)])
                database.rows.create_index([('a', direction)], name='candidate')
                cursor = database.command({'find': 'rows', 'hint': 'candidate',
                                           'filter': {'a': predicate}, 'batchSize': first})['cursor']
                result = [(bool(cursor['id']), cursor['firstBatch'])]
                if operation == 'new':
                    database.rows.insert_one({'_id': 20, 'a': [2, 7, 10]})
                elif operation == 'reinsert':
                    database.rows.delete_one({'_id': 1})
                    database.rows.insert_one({'_id': 1, 'a': [2, 7, 10]})
                else:
                    database.rows.update_one({'_id': 1}, {'$set': {'a': [2, 7, 10] if operation == 'array' else 7}})
                while cursor['id']:
                    cursor = database.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 1})['cursor']
                    result.append((bool(cursor['id']), cursor['nextBatch']))
                actual.append(result)
                connection.drop_database(database.name)
            compare(actual, expected, cases)
            expected = actual
    print('secondary_range_mutations', len(cases), 'passed', flush=True)
    return len(cases)


def secondary_large_range_keys(addresses, client):
    prefix = 'x' * (900 * 1024)
    values = [prefix + suffix for suffix in ['a', 'b', 'c', 'd']]
    queries = [{'a': {operator: values[1]}} for operator in ['$eq', '$gt', '$gte', '$lt', '$lte', '$ne']]
    queries += [{'a': {'$in': [values[0], values[2]]}}, {'a': {'$nin': [values[0], values[2]]}}]
    patterns = [{'a': 1}, {'a': -1}, {'a': 1, 'b': -1}, {'a': -1, 'b': 1}]
    total = 0
    for pattern in patterns:
        expected = None
        for address in reversed(addresses):
            with client(address) as connection:
                database = connection.secondary_large_range
                database.rows.insert_many([{'_id': i, 'a': values[i // 2], 'b': prefix + str(i)} for i in range(8)])
                database.rows.create_index(list(pattern.items()), name='candidate')
                cases = [{'find': 'rows', 'filter': query, 'hint': 'candidate', 'batchSize': 1,
                          'projection': {'_id': 1}} for query in queries]
                actual = [trace(database, command, 1) for command in cases]
                compare(actual, expected, list(range(len(cases))))
                expected = actual
                connection.drop_database(database.name)
        total += len(queries)
    print('secondary_large_range_keys', total, 'passed', flush=True)
    return total
