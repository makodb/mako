"""Aggregation parsing, streaming count stages and cursor lifetime against 8.0."""
from itertools import product

from bson import BSON, Binary, Decimal128, Int64
from pymongo.errors import OperationFailure
from pymongo.server_api import ServerApi


def reply(db, command):
    try:
        response = db.command(command)
    except OperationFailure as error:
        return ('error', error.code, error.details.get('codeName'))
    cursor = response['cursor']
    rows = cursor.get('firstBatch', cursor.get('nextBatch'))
    return ('ok', cursor, rows)


def drain(db, command):
    result = reply(db, command)
    if result[0] == 'error':
        return result
    trace = []
    while True:
        _, cursor, rows = result
        trace.append((bool(cursor['id']), cursor['ns'], [BSON.encode(row) for row in rows]))
        if not cursor['id']:
            break
        result = reply(db, {'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 2})
        if result[0] == 'error':
            trace.append(result)
            break
    return trace


def compare(actual, expected, cases):
    if expected is None:
        return
    differences = [(index, repr(cases[index])[:250], repr(got)[:600], repr(wanted)[:600])
                   for index, (got, wanted) in enumerate(zip(actual, expected)) if got != wanted]
    assert len(actual) == len(expected)
    assert not differences, (len(differences), differences[:12])


def aggregate_cases(addresses, client):
    operands = [None, True, False, '', '1', [], {}, -2, -1, 0, 1, 2, 1.0, -0.0, 1.5,
                float('nan'), float('inf'), float('-inf'), Int64(2**63-1), -2**63,
                float(2**63), Decimal128('1'), Decimal128('1.1'), Decimal128('0.5'),
                Decimal128('9223372036854775807'), Decimal128('9223372036854775808'),
                Decimal128('NaN'), Decimal128('Infinity'), Decimal128('1E-6176')]
    pipelines = [[{operator: value}] for operator, value in product(['$skip', '$limit'], operands)]
    pipelines += [[{'$count': value}] for value in operands + ['n', '_id', '$x', 'a.b', 'a\0b', '名字', '$.\0']]
    pipelines += [[None], [1], [[]], [{}], [{'$skip': 1, '$limit': 2}], [{'$unknown': 1}],
                  [{'$skip': -1}, {'$unknown': 1}], [{'$skip': -1}, {}], [{'$skip': -1}, None],
                  [{'$skip': 0}] * 1000, [{'$skip': 0}] * 1001,
                  [{'$skip': 0}] * 1000 + [{'$unknown': 1}]]
    commands = [{'aggregate': 'rows', 'pipeline': p, 'cursor': {'batchSize': 0}} for p in pipelines]
    commands += [{'aggregate': 'rows', 'cursor': {}}, {'aggregate': 'rows', 'pipeline': []}]
    commands += [{'aggregate': 'rows', 'pipeline': value, 'cursor': {}} for value in [None, 1, {}, 'x']]
    commands += [{'aggregate': 'rows', 'pipeline': [], 'cursor': value} for value in [None, 1, [], False, {'unknown': 1}]]
    commands += [{'aggregate': 'rows', 'pipeline': [], 'cursor': {'batchSize': value}}
                 for value in operands + [-0.1, -0.9, 0.1, 0.9, 2.5, Decimal128('-0.1'), Decimal128('1.5'), Decimal128('2.5')]]
    commands += [{'aggregate': 'rows', 'pipeline': [], 'cursor': {}, 'allowDiskUse': value}
                 for value in [None, 0, 1, False, True]]
    commands += [{'aggregate': 'rows', 'pipeline': [], 'explain': value} for value in [None, 1, False]]
    commands += [{'aggregate': value, 'pipeline': pipeline, 'cursor': {}}
                 for value, pipeline in product([None, False, True, '', 0, 1, 1.0, Decimal128('1'), 1.5], [[], [{'$count': 'n'}]])]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.aggregate_parser
            db.rows.insert_many([{'_id': i} for i in range(3)])
            actual = []
            for command in commands:
                actual.append(drain(db, command))
            compare(actual, expected, commands)
            expected = actual
    count = len(commands)
    pool = [{'$skip': 0}, {'$skip': 1}, {'$skip': 4}, {'$limit': 1}, {'$limit': 3}, {'$count': 'n'}]
    pipelines = [[]] + [[stage] for stage in pool] + [list(stages) for stages in product(pool, repeat=2)]
    pipelines += [list(stages) for stages in product(pool, repeat=3)]
    cases = list(product(pipelines, [0, 1, 2, 7], ['rows', 'empty', 'missing']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.aggregate_stream
            db.rows.insert_many([{'_id': i, 'a': [Int64(i), Decimal128(str(i)), Binary(bytes([i]))]} for i in range(6)])
            db.create_collection('empty')
            actual = []
            for pipeline, batch, collection in cases:
                command = {'aggregate': collection, 'pipeline': pipeline, 'cursor': {'batchSize': batch}}
                result = reply(db, command)
                trace = []
                while result[0] != 'error':
                    _, cursor, rows = result
                    trace.append((bool(cursor['id']), [BSON.encode(row) for row in rows]))
                    if not cursor['id']:
                        break
                    result = reply(db, {'getMore': cursor['id'], 'collection': collection, 'batchSize': 2})
                if result[0] == 'error':
                    trace.append(result)
                actual.append(trace)
            compare(actual, expected, cases)
            expected = actual
    count += len(cases)
    return (count + aggregate_lifecycle(addresses, client) + aggregate_bytes(addresses, client)
            + aggregate_pending(addresses, client) + aggregate_byte_boundary(addresses, client))


def aggregate_lifecycle(addresses, client):
    pipelines = [[], [{'$limit': 1}], [{'$skip': 2}], [{'$count': 'n'}],
                 [{'$limit': 1}, {'$count': 'n'}], [{'$count': 'n'}, {'$limit': 1}]]
    cases = list(product(pipelines, [0, 1], [False, True], ['insert', 'drop', 'rename', 'database', 'kill']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.aggregate_lifecycle
            actual = []
            for pipeline, batch, exists, change in cases:
                connection.drop_database(db.name)
                if exists:
                    db.rows.insert_many([{'_id': i} for i in range(3)])
                result = reply(db, {'aggregate': 'rows', 'pipeline': pipeline, 'cursor': {'batchSize': batch}})
                assert result[0] == 'ok', result
                _, cursor, rows = result
                trace = [(bool(cursor['id']), [BSON.encode(row) for row in rows])]
                if cursor['id']:
                    if change == 'insert': db.rows.insert_one({'_id': 99})
                    elif change == 'drop': db.rows.drop()
                    elif change == 'rename' and exists: db.rows.rename('renamed')
                    elif change == 'database': connection.drop_database(db.name)
                    elif change == 'kill': db.command({'killCursors': 'rows', 'cursors': [cursor['id']]})
                    for _ in range(2):
                        result = reply(db, {'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 10})
                        if result[0] == 'error': trace.append(result)
                        else: trace.append((bool(result[1]['id']), [BSON.encode(row) for row in result[2]]))
                actual.append(trace)
            compare(actual, expected, cases)
            expected = actual
            with client(address, server_api=ServerApi('1', strict=True, deprecation_errors=True)) as stable:
                stable.aggregate_driver.rows.insert_many([{'_id': i} for i in range(4)])
                assert list(stable.aggregate_driver.rows.aggregate([{'$skip': 1}, {'$count': 'n'}], batchSize=1)) == [{'n': 3}]
    return len(cases) + 1


def aggregate_bytes(addresses, client):
    expected = None
    cases = [[], [{'$skip': 1}], [{'$limit': 2}], [{'$count': 'n'}], [{'$limit': 2}, {'$count': 'n'}]]
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=60000) as connection:
            db = connection.aggregate_bytes
            db.rows.insert_many([{'_id': i, 'a': 'x' * (6 * 1024 * 1024)} for i in range(4)])
            actual = []
            for pipeline in cases:
                cursor = db.command({'aggregate': 'rows', 'pipeline': pipeline, 'cursor': {'batchSize': 100}})['cursor']
                trace = []
                while True:
                    rows = cursor.get('firstBatch', cursor.get('nextBatch'))
                    trace.append((bool(cursor['id']), [(row.get('_id'), row.get('n'), len(row.get('a', ''))) for row in rows]))
                    if not cursor['id']: break
                    cursor = db.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 100})['cursor']
                actual.append(trace)
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def aggregate_pending(addresses, client):
    cases = list(product([6, 8], [2, 3, 4], [[], [{'$limit': 3}]], ['update', 'delete']))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=60000) as connection:
            db = connection.aggregate_pending
            actual = []
            for mib, count, pipeline, change in cases:
                db.rows.drop()
                size = mib * 1024 * 1024 - len(BSON.encode({'_id': 0, 'a': ''}))
                db.rows.insert_many([{'_id': i, 'a': 'x' * size} for i in range(count)])
                cursor = db.command({'aggregate': 'rows', 'pipeline': pipeline, 'cursor': {'batchSize': 100}})['cursor']
                trace = []
                changed = False
                while True:
                    rows = cursor.get('firstBatch', cursor.get('nextBatch'))
                    trace.append((bool(cursor['id']), [(row['_id'], len(row['a']), row['a'][:1]) for row in rows]))
                    if not cursor['id']: break
                    if not changed:
                        if change == 'update': db.rows.update_one({'_id': 2}, {'$set': {'a': 'y' * size}})
                        else: db.rows.delete_one({'_id': 2})
                        changed = True
                    cursor = db.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 100})['cursor']
                actual.append(trace)
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def aggregate_byte_boundary(addresses, client):
    cases = list(product([27, 28, 29, 30], [0, 100])) + [(None, 0), (None, 100)]
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=60000) as connection:
            db = connection.aggregate_byte_boundary
            actual = []
            for delta, first in cases:
                db.rows.drop()
                target = 16 * 1024 * 1024 if delta is None else 8 * 1024 * 1024 - delta
                size = target - len(BSON.encode({'_id': 0, 'a': ''}))
                db.rows.insert_many([{'_id': i, 'a': 'x' * size} for i in range(1 if delta is None else 3)])
                cursor = db.command({'aggregate': 'rows', 'pipeline': [], 'cursor': {'batchSize': first}})['cursor']
                trace = []
                while True:
                    rows = cursor.get('firstBatch', cursor.get('nextBatch'))
                    trace.append((bool(cursor['id']), [row['_id'] for row in rows]))
                    if not cursor['id']: break
                    cursor = db.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 100})['cursor']
                actual.append(trace)
            compare(actual, expected, cases)
            expected = actual
    return len(cases)
