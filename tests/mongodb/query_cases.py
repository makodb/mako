"""Predicate differential tests. Natural result order is intentionally ignored."""
from datetime import datetime, timezone
from bson import Binary, Code, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex, Timestamp
from pymongo.errors import OperationFailure


def query_cases(addresses, client):
    numbers = [Int64(-(2**63)), -(2**53), Int64(2**53+1), Int64(2**63-1),
               -3, -1.5, -0.0, 0, 1, 1.25, 1.1, 2, 3, float('inf'),
               float('-inf'), float('nan'), 5e-324, Decimal128('1.1'),
               Decimal128('1.250'), Decimal128('1E-6176'),
               Decimal128('-1E-6176'), Decimal128('9E+6111'),
               Decimal128('NaN'), Decimal128('Infinity'), Decimal128('-Infinity')]
    values = [None, True, False, '', '1', 'a', {}, {'b': None}, {'b': 1},
              {'b': [1, None]}, [], [None], [1], [[1]], [[None]], [{}],
              [1, {}], [{'b': 1}], [[{'b': 1}]], [{'0': 7}, 8], [7, {'0': 8}],
              {'0': 7}, [1, 5], [[1, 5]], {'b': {'c': 1}}, {'b': []},
              {'a': 1, 'b': 2}, {'b': 2, 'a': 1}, {'z': 'a'}, {'a': 99},
              Binary(b'ab', 0), Binary(b'ab', 128), Binary(b'a', 0), Binary(b'ab', 2),
              ObjectId('000000000000000000000001'), ObjectId('000000000000000000000002'),
              datetime(2020, 1, 1, tzinfo=timezone.utc), Timestamp(1, 2), Timestamp(2, 1),
              Regex('a'), Code('x'), Code('x', {'a': 1}), Code('x', {'a': 2}), MinKey(), MaxKey()]
    rows = [{'_id': 0}] + [{'_id': i+1, 'a': value, 'group': i % 3} for i, value in enumerate(values + numbers)]
    queries = [{}]
    for path in ['a', 'a.b', 'a.0', 'a.0.b', 'a.0.0', 'a.00', 'a.b.c']:
        for value in [None, 1, [], [1], 7, 8]:
            queries.extend([{path: value}, {path: {'$ne': value}},
                            {path: {'$in': [value]}}, {path: {'$nin': [value]}}])
        for exists in [True, False, 0, 1, None, 'false', {}, []]:
            queries.append({path: {'$exists': exists}})
    for value in values + numbers:
        for operator in ['$eq', '$lt', '$lte', '$gt', '$gte', '$ne']:
            queries.append({'a': {operator: value}})
    queries.extend([
        {'a': {'$gt': 1, '$lt': 5}}, {'a': {'$elemMatch': {'$gt': 1, '$lt': 5}}},
        {'a': {'$elemMatch': {'$gte': 1, '$lte': 5}}},
        {'a': {'$elemMatch': {'b': 1}}}, {'a': {'$elemMatch': {'b': None}}},
        {'a': {'$elemMatch': {'0': 1}}}, {'a': {'$elemMatch': {}}},
        {'a': {'$elemMatch': {'$or': [{'b': 1}, {'b': None}]}}},
        {'a': {'$elemMatch': {'$not': {'$eq': 1}}}},
        {'a': {'$not': {'$gt': 1, '$lt': 5}}},
        {'a': {'$in': []}}, {'a': {'$nin': []}}, {'a': {'$all': []}},
        {'a': {'$in': [None, 1, [1]]}}, {'a': {'$nin': [None, 1, [1]]}},
        {'a': {'$all': [1, 5]}}, {'a': {'$all': [[1, 5]]}},
        {'a': {'$all': [{'$elemMatch': {'$gte': 1}}, {'$elemMatch': {'$lte': 5}}]}},
        {'a': {'$all': [{'$elemMatch': {'b': 1}}, 1]}},
        {'a': {'$all': [1, {'$elemMatch': {'b': 1}}]}},
        {'a': {'$elemMatch': {'$and': [{'b': 1}, {'b': {'$exists': True}}]}}},
        {'$and': [{'group': 1}, {'a': {'$gt': 0}}]},
        {'$or': [{'group': 2}, {'a.b': None}]},
        {'$nor': [{'a': None}, {'a': {'$lt': 0}}]},
        {'$comment': 'matching', 'group': 1},
    ])
    for path in ['a', 'a.0', 'a.b']:
        for size in [0, 1, 2, 3, 1.0, 1.5, Decimal128('2.0'), Decimal128('1.5'), Int64(2**32)]:
            queries.append({path: {'$size': size}})
    invalid = [
        {'$or': []}, {'$and': {}}, {'$nor': [1]}, {'$unknown': 1},
        {'a': {'$not': {}}}, {'a': {'$not': 1}}, {'a': {'$not': {'b': 1}}},
        {'a': {'$unknown': 1}}, {'a': {'$in': 1}}, {'a': {'$nin': {}}},
        {'a': {'$in': [{'$gt': 1}]}}, {'a': {'$size': -1}},
        {'a': {'$elemMatch': 1}}, {'$or': [{}, {'a': {'$unknown': 1}}]},
    ]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            collection = connection.query_compatibility.rows
            collection.insert_many(rows)
            actual = []
            for index, query in enumerate(queries):
                try:
                    result = sorted(row['_id'] for row in collection.find(query).batch_size(3))
                except OperationFailure as error:
                    result = ('error', error.code)
                if expected is not None:
                    assert result == expected[index], (index, query, result, expected[index])
                actual.append(result)
            for index, query in enumerate(invalid):
                try:
                    list(collection.find(query))
                except OperationFailure as error:
                    result = error.code
                else:
                    raise AssertionError(('invalid query succeeded', query))
                if expected is not None:
                    assert result == expected[len(queries) + index], (query, result, expected[len(queries) + index])
                actual.append(result)
            expected = actual
            limited = list(collection.find({'a': {'$gte': 0}}).limit(3).batch_size(1))
            assert len(limited) == 3
            matching = {row['_id'] for row in collection.find({'a': {'$gte': 0}})}
            assert set(row['_id'] for row in limited) <= matching
            # Parsing must reject an invalid branch before a matching branch
            # can delete anything, even in an unordered batch.
            before = sorted(row['_id'] for row in collection.find())
            response = collection.database.command({'delete': 'rows', 'ordered': False, 'deletes': [
                {'q': {'$or': [{}, {'a': {'$unknown': 1}}]}, 'limit': 0},
                {'q': {'_id': 0, 'a': {'$exists': True}}, 'limit': 0}]})
            assert response['n'] == 0 and response['writeErrors'][0]['index'] == 0
            assert sorted(row['_id'] for row in collection.find()) == before
            selected = sorted(row['_id'] for row in collection.find({'group': 1}))
            assert collection.delete_many({'group': 1}).deleted_count == len(selected)
            assert all(row['_id'] not in selected for row in collection.find())
            remaining = list(collection.find({'a': {'$exists': True}}))
            assert collection.delete_one({'a': {'$exists': True}}).deleted_count == 1
            assert len(list(collection.find({'a': {'$exists': True}}))) == len(remaining) - 1
            all_rows = list(collection.find())
            assert collection.delete_many({}).deleted_count == len(all_rows)
            assert list(collection.find()) == []
    return len(queries) + len(invalid)
