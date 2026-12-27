"""Ordered find results, pagination, and spilling compared with MongoDB 8.0."""
from datetime import datetime, timezone
from bson import BSON, Binary, Code, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex, Timestamp
from pymongo.errors import OperationFailure


def drain(database, command):
    cursor = database.command(command)['cursor']
    rows = cursor['firstBatch']
    while cursor['id']:
        cursor = database.command({'getMore': cursor['id'], 'collection': command['find'], 'batchSize': 2})['cursor']
        rows.extend(cursor['nextBatch'])
    return rows


def sort_cases(addresses, client):
    values = [None, True, False, '', 'a', {}, {'b': None}, {'b': 1}, {'b': [3, 1]},
              [], [None], [1], [[1]], [[None]], [{}], [1, {}], [{'b': 1}],
              [[{'b': 1}]], [7, 8], {'b': {'c': 1}}, {'b': []},
              {'a': 1, 'b': 2}, {'b': 2, 'a': 1}, {'z': 'a'}, {'a': 99},
              Binary(b'ab', 0), Binary(b'ab', 128), Binary(b'a', 0), Binary(b'ab', 2),
              ObjectId('000000000000000000000001'),
              datetime(2020, 1, 1, tzinfo=timezone.utc), Timestamp(1, 2),
              Regex('a'), Code('x'), Code('x', {'a': 1}), MinKey(), MaxKey(),
              Int64(-(2**63)), -(2**53), Int64(2**53+1), Int64(2**63-1),
              -3, -1.5, -0.0, 0, 1, 1.25, 1.1, 2, 3, float('inf'), float('-inf'),
              float('nan'), 5e-324, Decimal128('1.1'), Decimal128('1.250'),
              Decimal128('1E-6176'), Decimal128('-1E-6176'), Decimal128('9E+6111'),
              Decimal128('NaN'), Decimal128('Infinity'), Decimal128('-Infinity'),
              [{'b': 1, 'c': 8}, {'b': 2, 'c': 3}],
              [{'b': [3, 1], 'c': 7}, {'b': 2, 'c': 3}],
              [{'b': [1]}, {'c': [2]}], [1, {'b': 2}, {}]]
    rows = [{'_id': 0}] + [{'_id': i+1, 'a': value, 'group': i % 3} for i, value in enumerate(values)]
    cases = []
    for path in ['a', 'a.b', 'a.b.c', 'a.0', 'a.0.b', 'a.0.0', 'a.01', 'a.99', 'group', 'missing']:
        for direction in [1, -1]:
            for skip in [0, 1, 15, 100]:
                for limit in [0, 1, 5]:
                    cases.append({'find': 'rows', 'sort': {path: direction, '_id': 1}, 'skip': skip,
                                  'limit': limit, 'batchSize': 2, 'projection': {'_id': 1}})
    for spec in [{'a.b': 1, 'a.c': 1}, {'a.b': 1, 'a.c': -1}, {'a.b': -1, 'a.c': 1},
                 {'a': 1, 'a.b': -1}, {'a.b': 1, 'a': -1}, {'group': -1, 'a.b': 1}]:
        for batch in [0, 1, 20]:
            cases.append({'find': 'rows', 'sort': {**spec, '_id': 1}, 'batchSize': batch, 'projection': {'_id': 1}})
    for name in ['skip', 'limit', 'batchSize']:
        for value in [-1, -0.5, -1.5, -0.0, 0, 1, 1.5, Decimal128('1.5'), Decimal128('2.5'),
                      float('nan'), float('inf'), float('-inf'), Decimal128('NaN'), Decimal128('Infinity'),
                      Decimal128('-Infinity'), Decimal128('1E5000'), Int64(2**63-1), None, True, '1', {}, []]:
            cases.append({'find': 'rows', 'sort': {'_id': 1}, 'projection': {'_id': 1}, name: value})
    for value in [0, 2, -2, 1.0, 1.1, 1.9, Decimal128('1.0'), Decimal128('1.1'), Decimal128('1.5'),
                  float('nan'), float('inf'), True, None, 'asc']:
        cases.append({'find': 'rows', 'sort': {'a': value, '_id': 1}, 'projection': {'_id': 1}})
    for spec in [{'': 1}, {'a.': 1}, {'a..b': 1}, {'a.$b': 1}, {'$b': 1}, None, [], 1, True]:
        cases.append({'find': 'rows', 'sort': spec})
    for value in [True, False, None, 1, 'yes', [], {}]:
        cases.append({'find': 'rows', 'allowDiskUse': value, 'sort': {'_id': 1}, 'limit': 1})
    # The sort key is read from the original row, including when a projection
    # replaces that same field or excludes it.
    for projection in [{'a': {'$literal': 0}, '_id': 1}, {'copy': '$a', '_id': 1}, {'a': 0}]:
        cases.append({'find': 'rows', 'filter': {'group': 1}, 'sort': {'a': 1, '_id': 1}, 'skip': 2, 'limit': 7, 'projection': projection})
    for name in ['rows', 'missing']:
        for count in [32, 33]:
            for batch in [0, 1]:
                # Add _id first so successful outputs have a deterministic order.
                cases.append({'find': name, 'sort': {'_id': 1, **{f'f{i}': 1 for i in range(count-1)}},
                              'batchSize': batch, 'projection': {'_id': 1}})
    numeric_rows = [
        {'a': [3, 1], 'b': [4, 2]}, {'a': [], 'b': [1]},
        {'a': [{'b': [3, 1]}, {'b': 2}]}, {'a': [{'b': [3, 1]}, {'b': [4, 2]}]},
        {'a': [{'b': [3, 1], 'c': [4, 2]}]}, {'a': [{'b': 1}, {'0': 5}]},
        {'a': [{'9': 5}]}, {'a': {'0': [3, 1]}}, {'a': [[3, 1], [2]]},
        {'a': [[{'b': 2}], [{'b': 1}]]}, {'a': [[{'0': 5}]]},
        {'a': [{'01': 9}, {'01': 2}]}, {'a': [{'b': []}, {'b': None}]},
    ]
    for index in range(len(numeric_rows)):
        for spec in [{'a.0': 1, 'b': 1}, {'a.0.b': 1, 'a.b': 1}, {'a.0.b': 1, 'a.c': 1},
                     {'a.0.b': 1, 'a.1.b': 1}, {'a.0': 1}, {'a.9': 1}, {'a.01': 1},
                     {'a.0.b': 1}, {'a.0.0': 1}, {'a.b': 1, 'a.0.b': 1}]:
            # Compare each array document with scalar/object anchors. A lone
            # document would check errors but could not detect a wrong key.
            for direction in [1, -1]:
                cases.append({'find': f'numeric{index}', 'sort': {**{key: direction for key in spec}, '_id': 1},
                              'projection': {'_id': 1}})
    for query in [{'_id': 1}, {'_id': {'$eq': 1}}, {'_id': 99}]:
        for spec in [{'a': 1, 'b': 1}, {f'f{i}': 1 for i in range(33)}]:
            for skip in [0, 1]:
                for batch in [0, 1]:
                    cases.append({'find': 'point', 'filter': query, 'sort': spec, 'skip': skip, 'batchSize': batch,
                                  'projection': {'_id': 1}})
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            database = connection.sort_compatibility
            database.rows.insert_many(rows)
            database.point.insert_one({'_id': 1, 'a': [1, 2], 'b': [3, 4]})
            for index, row in enumerate(numeric_rows):
                anchors = [{'_id': 0}, {'_id': 1, 'a': None}, {'_id': 2, 'a': {'b': 2, 'c': 5, '0': 2}},
                           {'_id': 3, 'a': {'b': 1, '0': {'b': 2}, '1': {'b': 1}}}]
                database[f'numeric{index}'].insert_many([*anchors, {'_id': 4, **row}])
            actual = []
            for index, command in enumerate(cases):
                try:
                    outcome = [BSON.encode(row) for row in drain(database, command)]
                except OperationFailure as error:
                    outcome = ('error', error.code)
                if expected is not None:
                    assert outcome == expected[index], (index, command, outcome, expected[index])
                actual.append(outcome)
            expected = actual
            # Natural order is unspecified. Skip must match each endpoint's own
            # order, with filtering before skip and projection after it.
            baseline = list(database.rows.find({'group': 2}))
            for batch in [0, 1, 2]:
                for skip in [0, 3, 999]:
                    got = drain(database, {'find': 'rows', 'filter': {'group': 2}, 'skip': skip, 'limit': 5,
                                           'projection': {'_id': 1}, 'batchSize': batch})
                    assert got == [{'_id': row['_id']} for row in baseline[skip:skip+5]]
            for batch in [0, 1]:
                assert drain(database, {'find': 'rows', 'filter': {'_id': 1}, 'skip': 1, 'batchSize': batch}) == []
            for row in [{'a': [], 'b': []}, {'a': [1, 2], 'b': [3]}, {'a': [{'x': [1], 'y': [2]}]}]:
                database.parallel.drop()
                database.parallel.insert_one(row)
                spec = {'a': 1, 'b': 1} if 'b' in row else {'a.x': 1, 'a.y': 1}
                try:
                    drain(database, {'find': 'parallel', 'sort': spec})
                    raise AssertionError('parallel arrays accepted')
                except OperationFailure as error:
                    assert error.code == 2
                deferred = database.command({'find': 'parallel', 'sort': spec, 'batchSize': 0})['cursor']
                try:
                    database.command({'getMore': deferred['id'], 'collection': 'parallel'})
                    raise AssertionError('deferred parallel arrays accepted')
                except OperationFailure as error:
                    assert error.code == 2
            # Cursor lifecycle, including generation validation of materialized rows.
            cursor = database.command({'find': 'rows', 'sort': {'a': 1}, 'batchSize': 1})['cursor']
            database.rows.drop()
            for code in [175, 43]:
                try:
                    database.command({'getMore': cursor['id'], 'collection': 'rows'})
                    raise AssertionError('dropped sorted cursor survived')
                except OperationFailure as error:
                    assert error.code == code
            database.stage.insert_many([{'_id': 1, 'a': 'bad'}, {'_id': 2, 'a': [1, 2]}, {'_id': 3, 'a': 'bad'}])
            # Skipped and limited-away documents must not execute a projection.
            result = drain(database, {'find': 'stage', 'sort': {'_id': 1}, 'skip': 1, 'limit': 1,
                                      'projection': {'value': {'$slice': ['$a', 1]}}})
            assert result == [{'_id': 2, 'value': [1]}]
            database.stage.delete_one({'_id': 3})
            assert drain(database, {'find': 'stage', 'skip': 1, 'projection': {'value': {'$slice': ['$a', 1]}}}) == result
            # Exceed the sort memory budget, then drain byte-limited batches.
            payload = 'x' * (9 * 1024 * 1024)
            for index in range(14):
                database.large.insert_one({'_id': index, 'v': 14-index, 'payload': payload})
            for allow in [False, True]:
                command = {'find': 'large', 'sort': {'v': 1}, 'allowDiskUse': allow, 'batchSize': 1}
                if not allow:
                    try:
                        database.command(command)
                        raise AssertionError('sort exceeded memory without disk use')
                    except OperationFailure as error:
                        assert error.code == 292
                else:
                    cursor = database.command(command)['cursor']
                    ids = [row['_id'] for row in cursor['firstBatch']]
                    while cursor['id']:
                        cursor = database.command({'getMore': cursor['id'], 'collection': 'large', 'batchSize': 2})['cursor']
                        ids.extend(row['_id'] for row in cursor['nextBatch'])
                    assert ids == list(reversed(range(14)))
            # A simple projection can precede the sort only if it preserves
            # the sort field. Otherwise the reference retains full source rows.
            for projection in [{'v': 1}, {'payload': 0}]:
                result = drain(database, {'find': 'large', 'sort': {'v': 1}, 'allowDiskUse': False,
                                          'projection': projection})
                assert [row['_id'] for row in result] == list(reversed(range(14)))
            for projection in [{'_id': 1}, {'copy': '$v'}, {'copy': {'$literal': 1}}]:
                try:
                    drain(database, {'find': 'large', 'sort': {'v': 1}, 'allowDiskUse': False,
                                     'projection': projection})
                    raise AssertionError('sort did not retain its source rows')
                except OperationFailure as error:
                    assert error.code == 292
            for skip in [0, 2]:
                cursor = database.command({'find': 'large', 'sort': {'v': 1}, 'allowDiskUse': False,
                                           'skip': skip, 'limit': 2, 'batchSize': 1})['cursor']
                assert cursor['firstBatch'][0]['_id'] == 13-skip
                cursor = database.command({'getMore': cursor['id'], 'collection': 'large'})['cursor']
                assert cursor['nextBatch'][0]['_id'] == 12-skip and cursor['id'] == 0
            database.large.drop()
    return len(cases) + 29
