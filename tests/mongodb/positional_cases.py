"""Positional find projections, including matching offsets and cursor lifetime."""
from bson import BSON, Decimal128, Regex
from pymongo.errors import OperationFailure
from sort_cases import drain


def positional_cases(addresses, client):
    rows = [
        {'_id': 1, 'a': [1, 2, 3], 'b': [10, 20, 30]},
        {'_id': 2, 'a': [3, 2, 1], 'b': [30, 10, 20]},
        {'_id': 3, 'a': {'b': [1, 2, 3]}},
        {'_id': 4, 'a': [{'b': [1, 2], 'c': 9}, {'b': [2, 3], 'c': 8}]},
        {'_id': 5, 'a': []}, {'_id': 6, 'a': 1}, {'_id': 7},
        {'_id': 8, 'a': [[1, 2], [2, 3]]},
        {'_id': 9, 'a': [None, {}, {'b': 2}, {'b': 3}]},
        {'_id': 10, 'a': {'b': [{'c': 1}, {'c': 2}]}},
        {'_id': 11, 'a': [{'b': {'c': [2, 3]}}]},
        {'_id': 12, 'a': ['abc', 'def', 'ABC'], 'b': [1]},
        {'_id': 13, 'a': [Regex('a'), Regex('b')]},
        {'_id': 14, 'a': [0, {'0': 2}, {'0': [1, 2]}, [1, 2]]},
        {'_id': 15, 'a': [[], [1], [[2]]]},
    ]
    filters = [{}, {'_id': 6}, {'a': 2}, {'a': None}, {'a': [1, 2, 3]},
               {'a': [1, 2]}, {'a': Regex('a', 'i')},
               {'a': {'$gt': 1, '$lt': 3}}, {'a': {'$lt': 3, '$gt': 1}},
               {'a': {'$eq': 2, '$gt': 0}}, {'a': {'$gte': 2, '$lte': 2}},
               {'a': {'$all': [1, 3]}}, {'a': {'$all': [3, 1]}},
               {'a': {'$in': [[1, 2, 3], 2]}}, {'a': {'$in': [2]}},
               {'a': {'$elemMatch': {'$gt': 1, '$lt': 3}}},
               {'a': {'$elemMatch': {'b': 2}}},
               {'a': {'$all': [{'$elemMatch': {'b': 2}}, {'$elemMatch': {'b': 3}}]}},
               {'a.b': 2}, {'a.b.c': 2}, {'a.b': {'$exists': True}},
               {'a.0': 1}, {'a.1': 2}, {'a.0.b': 2}, {'a.0.0': 1},
               {'a.0': 2}, {'a.0': {'$exists': True}}, {'a.0': [1, 2]},
               {'a': 2, 'b': 20}, {'b': 20, 'a': 2},
               {'a': {'$not': {'$eq': 4}}, 'b': 20},
               {'$or': [{'a': 2}]}, {'$or': [{'a': 2}, {'a': 3}]},
               {'$or': [{'a': 2}, {'b': 20}]},
               {'$or': [{'a': 2}, {'a': {'$gt': 2}}]},
               {'$or': [{'a': Regex('a')}, {'a': Regex('d')}]},
               {'$or': [{'a': {'$eq': Regex('a')}}, {'a': {'$eq': Regex('b')}}]},
               {'$and': [{'a': {'$gt': 1}}, {'a': {'$lt': 3}}]},
               {'$nor': [{'a': 2}]}]
    for condition in [{'$gt': 1}, {'$gte': 2}, {'$lt': 3}, {'$lte': 2},
                      {'$ne': 1}, {'$nin': [1, 2]}, {'$exists': True},
                      {'$size': 3}, {'$type': 'array'}, {'$type': 'number'},
                      {'$type': ['array', 'number']}, {'$mod': [2, 0]},
                      {'$bitsAllSet': 2}, {'$bitsAnyClear': 1}, {'$regex': 'a'},
                      {'$bitsAllClear': 1}, {'$bitsAnySet': 2},
                      {'$type': 'number', '$gt': 1}, {'$size': 3, '$gt': 1}]:
        filters.append({'a': condition})
    cases = []
    for query in filters:
        for path in ['a.$', 'a.b.$', 'a.b.c.$', 'a.0.$', 'b.$', 'missing.$']:
            cases.append({'find': 'rows', 'filter': query, 'projection': {path: 1},
                          'sort': {'_id': 1}, 'batchSize': 2})
        # Check each document too: an early error in a multi-row query must
        # not hide incorrect offsets in later documents.
        for row in rows:
            for path in ['a.$', 'a.b.$']:
                cases.append({'find': 'rows', 'filter': {'$and': [{'_id': row['_id']}, query]},
                              'projection': {path: 1}, 'batchSize': 2})
    specs = [{'a.$': flag} for flag in [0, False, 0.0, Decimal128('0'), -1, True,
                                      float('nan'), None, [], '$a', {},
                                      {'$slice': 1}, {'$literal': 1}, {'$elemMatch': {}}]]
    specs += [
        {'a.$': 1, 'b.$': 1}, {'a.$': 1, 'b': 0}, {'b': 0, 'a.$': 1},
        {'a.$': 1, '_id': 0}, {'_id.$': 1}, {'a.$.b': 1}, {'a.$.$': 1},
        {'_id.$': 1, 'a': 0}, {'a': 0, '_id.$': 1},
        {'_id.$': 1, 'a.$': 1}, {'_id.$': 1, '_id': 0},
        {'a.$': 1, 'b.$': False}, {'a.$': 1, 'b.$': None},
        {'.$': 1}, {'a..$': 1}, {'a.$x.$': 1}, {'a.$.': 1},
        {'a': {'$': 1}}, {'$': 1}, {'a': {'b.$': 1}},
        {'a.$': 1, 'a': 1}, {'a': 1, 'a.$': 1}, {'a.$': 1, 'a.b': 1},
        {'a.b': 1, 'a.$': 1}, {'a.$': 1, 'a.b.$': 1},
        {'a.$': 1, 'b': {'$slice': 1}}, {'b': {'$slice': 1}, 'a.$': 1},
        {'a.$': 1, 'b': {'$elemMatch': {'$gt': 10}}},
        {'b': {'$elemMatch': {'$gt': 10}}, 'a.$': 1},
        {'a.$': 1, 'copy': '$a'}, {'copy': '$a', 'a.$': 1},
        {'a.b.$': 1, 'a.c': 1}, {'a.$': 1, 'b': 1}, {'b': 1, 'a.$': 1},
    ]
    for name in ['rows', 'missing']:
        for spec in specs:
            cases.append({'find': name, 'filter': {'a': 2}, 'projection': spec})
    for sort in [None, {'_id': -1}, {'a': 1, '_id': 1}, {'$natural': -1}]:
        for batch in [0, 1, 20]:
            for skip in [0, 1, 2]:
                for limit in [0, 1]:
                    case = {'find': 'rows', 'filter': {'a': {'$elemMatch': {'$gt': 1, '$lt': 3}}},
                            'projection': {'a.$': 1, 'copy': '$a'},
                            'batchSize': batch, 'skip': skip, 'limit': limit}
                    if sort is not None:
                        case['sort'] = sort
                    cases.append(case)
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.positional_compatibility
            db.rows.insert_many(rows)
            actual = []
            for index, case in enumerate(cases):
                try:
                    result = [BSON.encode(row) for row in drain(db, case)]
                except OperationFailure as error:
                    result = ('error', error.code)
                if expected is not None:
                    assert result == expected[index], (index, case, result, expected[index])
                actual.append(result)
            expected = actual
            for index in range(3):
                db.large.insert_one({'_id': index, 'a': [2, 'x' * (9 * 1024 * 1024)]})
            batch = db.command({'find': 'large', 'filter': {'a': 2},
                               'projection': {'a.$': 1}, 'batchSize': 10})['cursor']
            assert batch['firstBatch'] == [{'_id': index, 'a': [2]} for index in range(3)]
            assert batch['id'] == 0
            for copy in ['$a', {'$literal': 'y' * (9 * 1024 * 1024)}]:
                result = db.large.find_one({'a': 2}, {'a.$': 1, 'copy': copy})
                assert result['a'] == [2]
                assert len(BSON.encode(result)) > 9 * 1024 * 1024
            db.nested_large.insert_one({'_id': 1, 'a': {'b': [2, 'x' * (9 * 1024 * 1024)]}})
            result = db.nested_large.find_one({'a.b': 2},
                {'a.b.$': 1, 'a.copy': {'$literal': 'y' * (9 * 1024 * 1024)}})
            assert result['a']['b'] == [2] and len(result['a']['copy']) == 9 * 1024 * 1024
            db.errors.insert_many([{'_id': 1, 'a': [2]}, {'_id': 2, 'a': [1]}])
            first = db.command({'find': 'errors', 'filter': {'$or': [{'_id': 1}, {'a': 2}]},
                                'projection': {'a.$': 1}, 'batchSize': 0})['cursor']
            for code in [51246, 43]:
                try:
                    db.command({'getMore': first['id'], 'collection': 'errors'})
                except OperationFailure as error:
                    assert error.code == code, error
                else:
                    raise AssertionError('positional projection error left cursor usable')
    return len(cases) + 6
