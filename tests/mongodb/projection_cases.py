"""Find projections compared as BSON bytes, preserving field order and types."""
from bson import BSON, Decimal128, Int64
from pymongo.errors import OperationFailure


def projection_cases(addresses, client):
    rows = [
        {'_id': 0, 'a': {'x': [1, 2, 3], 'y': 9}, 'b': [{'x': [1, 2, 3], 'y': 4}, [{'x': [4, 5, 6]}]], 'c': [1, 2, 3]},
        {'_id': 1, 'z': 9, 'a': {'x': 1, 'y': 2}, 'b': [1, {'x': 2, 'y': 3}, [{'x': 4}, 8], None], 'c': [1, 2, 3, 4]},
        {'_id': 2, 'a': 5, 'b': [], 'c': None},
        {'_id': {'x': 1, 'y': 2}, 'a': [{'x': 1}, 2, [], [3, {'x': 4}]], 'b': None},
        {'_id': 3, 'a': None, 'c': []}, {'_id': 4},
        {'_id': 5, 'a': {'0': 1, 'x': {'y': 2, 'z': 3}}, 'b': [{'0': 3}, {'x': {'y': 4}}, {}]},
        {'_id': 6, 'a': [[[], [1, {'x': [1, 2, 3]}]]], 'c': [1, 1, 2]},
    ]
    specs = [{}, {'b': 1, 'a': 1}, {'_id': 0}, {'_id': 1}]
    for path in ['a', 'a.x', 'a.x.y', 'a.0', 'b', 'b.x', 'b.0', '_id.x', 'missing']:
        for flag in [0, 1, False, True, -1, 1.5, Decimal128('1.0'), -0.0]:
            specs.append({path: flag})
        specs.extend([{path: {'x': 1}}, {path: {'x': 0}}, {path: {'x': {'$literal': 7}}}])
    specs.extend([
        {'a': 1, '_id.x': 0}, {'a': 0, '_id.x': 1}, {'a': 1, 'b': 0}, {'a': 0, 'b': 1},
        {'a': 1, 'a.x': 1}, {'a.x': 1, 'a': 1}, {'a': 1, 'a.x': 0}, {'a.x': 0, 'a': 0},
        {'a.x': 1, 'a': {'y': 1}}, {'a': {'x': 1}, 'a.y': 1}, {'a.x': 1, 'a': {'x': 1}},
        {'': 1}, {'a.': 1}, {'.a': 1}, {'a..x': 1}, {'a.$x': 1},
        {'a.$': 0}, {'a.$.x': 1}, {'a': {}},
        {'a': {'$slice': 1, '$elemMatch': {}}}, {'a': {'$literal': 1, '$const': 2}},
    ])
    for argument in [0, 1, 2, -1, -3, 1.5, Decimal128('1.5'), Decimal128('2.5'),
                     Int64(2**32), Int64(-(2**32)), float('nan'), float('inf'),
                     [1, 2], [-3, 2], [1.5, 2.5], [0, 0], [1, -1], [], [1],
                     [1, 2, 3], True, '1', ['1', 2], ['$c', 2], ['$c', -2], ['$c', 1, 2],
                     ['$c', '2'], ['$c', 1.5], ['$c', 1, '2'], ['$c', 1, 1.5], ['$c', 0, -1]]:
        for path in ['c', 'a.x', 'b.x']:
            specs.append({path: {'$slice': argument}})
    for operation in [{'$slice': 1}, {'$elemMatch': {'$gte': 2}}]:
        for other in [{'_id': 0}, {'_id': 1}, {'a': 1}, {'a': 0}]:
            specs.append({'c': operation, **other})
    specs.extend([
        {'b': {'$elemMatch': {'x': 2}}}, {'a.x': {'$elemMatch': {'$gt': 0}}},
        {'b': {'$elemMatch': {}}}, {'b': {'$elemMatch': {'x': 999}}},
        {'b': {'$elemMatch': {'x': 2}}, 'c': 1}, {'b': {'$elemMatch': {'x': 2}}, 'z': 0},
        {'b': {'$elemMatch': {'x': 2}}, 'c': {'$slice': 1}}, {'a': {'$elemMatch': 1}},
    ])
    for value in ['$a.x', '$b.x', '$missing', '$$ROOT', '$$CURRENT.a', '$$REMOVE', '$',
                  '$$unknown', {'$literal': 1}, {'$const': {'x': 1}}, None,
                  [1, '$a.x', '$missing'], [{'x': '$a.x'}, {'y': '$missing'}]]:
        specs.append({'copy': value})
        specs.append({'z': 1, 'a.x': value})
    specs.extend([{'a': 0, 'copy': {'$literal': 1}}, {'a': 1, '_id': {'$literal': 3}},
                  {'a.y': 1, 'a.x': {'$literal': 4}}, {'a.x': {'$literal': 4}, 'a.y': 1},
                  {'b': {'$elemMatch': {'x': 2}}, 'copy': '$a'},
                  {'copy': '$a', 'b': {'$elemMatch': {'x': 2}}}])
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            database = connection.projection_compatibility
            collection = database.rows
            collection.insert_many(rows)
            actual = []
            for index, spec in enumerate(specs):
                try:
                    result = sorted(BSON.encode(row) for row in collection.find({}, spec).batch_size(2))
                except OperationFailure as error:
                    result = ('error', error.code)
                if expected is not None:
                    assert result == expected[index], (index, spec, result, expected[index])
                actual.append(result)
            expected = actual
            # Constant expressions are checked even when no documents exist;
            # expressions that depend on a missing row are not executed.
            for spec, code in [
                ({'a': {'$slice': [1, 0]}}, 28724),
                ({'copy': [{'$slice': [1, 0]}]}, 28724),
                ({'a': {'$slice': ['$c', '2']}}, None),
                ({'a': {'$slice': [None, 2]}}, None),
                ({'a': 0, 'copy': {'$slice': [1, 0]}}, 31252),
            ]:
                try:
                    result = list(database.missing.find({}, spec))
                except OperationFailure as error:
                    assert error.code == code, (spec, error.code, code)
                else:
                    assert code is None and result == []
            assert collection.find_one({'_id': 1}, {'a.x': 1, '_id': 0}) == {'a': {'x': 1}}
            deferred = database.command({'find': 'rows', 'filter': {'_id': 1}, 'projection': {'_id': 0, 'z': 1}, 'batchSize': 0})['cursor']
            result = database.command({'getMore': deferred['id'], 'collection': 'rows'})['cursor']
            assert result['nextBatch'] == [{'z': 9}] and result['id'] == 0
            # Batch accounting uses projected bytes, so these large source
            # documents fit together once the payload field is excluded.
            for index in range(3):
                database.large.insert_one({'_id': index, 'payload': 'x' * (9 * 1024 * 1024)})
            projected = database.command({'find': 'large', 'projection': {'_id': 1}, 'batchSize': 10})['cursor']
            assert len(projected['firstBatch']) == 3
            assert sorted(row['_id'] for row in projected['firstBatch']) == [0, 1, 2]
            source = {'_id': 1, 'payload': ''}
            source['payload'] = 'x' * (16 * 1024 * 1024 - len(BSON.encode(source)))
            database.maximum.insert_one(source)
            base_size = len(BSON.encode({'source': source, 'extra': ''}))
            extra_size = 16 * 1024 * 1024 + 16 * 1024 - base_size
            for extra, code in [(0, None), (extra_size, None), (extra_size + 1, 10334)]:
                spec = {'_id': 0, 'source': '$$ROOT', 'extra': {'$literal': 'y' * extra}}
                try:
                    result = database.command({'find': 'maximum', 'projection': spec})['cursor']['firstBatch']
                except OperationFailure as error:
                    assert error.code == code, (extra, error)
                else:
                    assert code is None
                    assert len(BSON.encode(result[0])) == base_size + extra
            assert database.maximum.find_one({'_id': 1}, {'_id': 1}) == {'_id': 1}
            try:
                list(database.large.find({}, {'copy': ['$payload', '$payload', '$payload']}))
            except OperationFailure as error:
                assert error.code == 10334
            else:
                raise AssertionError('oversized computed array succeeded')
            database.shrinking.insert_one({'_id': 1, 'a': [1, 'x' * (9 * 1024 * 1024)]})
            result = database.shrinking.find_one({}, {'a': {'$slice': 1}, 'copy': {'$literal': 'y' * (9 * 1024 * 1024)}})
            assert result['a'] == [1] and len(result['copy']) == 9 * 1024 * 1024
            database.errors.insert_many([{'_id': 1, 'c': [1, 2]}, {'_id': 2, 'c': 5}])
            spec = {'out': {'$slice': ['$c', 1]}}
            assert list(database.errors.find({}, spec).limit(1)) == [{'_id': 1, 'out': [1]}]
            first = database.command({'find': 'errors', 'projection': spec, 'batchSize': 1})['cursor']
            assert first['firstBatch'] == [{'_id': 1, 'out': [1]}]
            for code in [28724, 43]:
                try:
                    database.command({'getMore': first['id'], 'collection': 'errors'})
                except OperationFailure as error:
                    assert error.code == code
                else:
                    raise AssertionError('projection error did not invalidate the cursor')
    return len(specs) + 5
