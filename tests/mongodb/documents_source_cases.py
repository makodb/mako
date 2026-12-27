"""Outer documents source parsing, evaluation phases and cursor replies."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command


def capture(address, client, rows=None):
    if rows is None:
        rows = []
    operands = [None, False, 1, 'x', '$k', '$$missing', [], [{}],
                [{'_id': 1, 'a': 2}], [1], ['x'], [None],
                [{'$literal': 'x'}], {'$literal': []},
                {'$literal': [{'_id': 1, 'a': '$x'}]},
                {'$concatArrays': [[{'_id': 0}], [{'_id': 1}]]},
                {'$divide': [1, 0]}, '$$docs',
                [{'_id': 1, 'a': '$x'}], [{'_id': 1}, {'_id': 2}]]
    tails = [[], [{'$limit': 1}], [{'$match': {'$alwaysFalse': 1}}],
             [{'$project': {'a': {'$divide': [1, 0]}}}]]
    with client(address) as connection:
        db = connection.documents_source_probe
        connection.drop_database(db.name)
        db.rows.insert_one({'_id': 0})
        cases = []
        for collection, operand, tail, first in product([1, 'rows'], range(len(operands)), range(len(tails)), [0, 101]):
            cases.append(([collection, operand, tail, first], collection,
                          [{'$documents': operands[operand]}] + tails[tail], first))
        for pipeline, first in product([
                [{'$match': {}}, {'$documents': [{'_id': 1}]}],
                [{'$documents': []}, {'$documents': [{'_id': 1}]}],
                [{'$documents': []}] + [{'$count': 'n'}] * 498,
                [{'$documents': []}] + [{'$count': 'n'}] * 499,
                [{'$documents': []}] + [{'$count': 'n'}] * 500,
                [{'$documents': []}] + [{'$skip': 0}] * 996,
                [{'$documents': []}] + [{'$skip': 0}] * 997,
                [{'$documents': []}] + [{'$skip': 0}] * 999,
                [{'$documents': []}] + [{'$skip': 0}] * 1000,
            ], [0, 101]):
            cases.append((['layout', len(cases), first], 1, pipeline, first))
        for case, collection, pipeline, first in cases:
            command = {'aggregate': collection, 'pipeline': pipeline,
                       'let': {'docs': [{'_id': 3}, {'_id': 4}]},
                       'cursor': {'batchSize': first}}
            row = {'case': case, 'requests': [], 'replies': [], 'trace': []}
            rows.append(row)
            cursor_id = None
            cursor_collection = None
            for _ in range(30):
                row['requests'].append(BSON.encode(command).hex())
                reply = raw_command(address, db.name, command)
                row['replies'].append(reply.raw.hex())
                body = BSON(reply.raw).decode()
                if not body['ok']:
                    if body['code'] == 43:
                        assert cursor_id is not None and body['errmsg'] == f'cursor id {cursor_id} not found'
                        body['errmsg'] = 'cursor id <CURSOR_ID> not found'
                    row['trace'].append(['error', body])
                    if cursor_id is None or body['code'] == 43:
                        break
                else:
                    cursor = body['cursor']
                    cursor_id = cursor['id']
                    assert cursor['ns'].startswith(db.name + '.')
                    cursor_collection = cursor['ns'][len(db.name) + 1:]
                    row['trace'].append([bool(cursor_id), cursor['ns'],
                                         [BSON.encode(d).hex() for d in cursor.get('firstBatch', cursor.get('nextBatch'))]])
                    if not cursor_id:
                        break
                command = {'getMore': cursor_id, 'collection': cursor_collection,
                           'batchSize': max(first, 1)}
            else:
                raise AssertionError(('cursor did not exhaust', row['case']))
        connection.drop_database(db.name)
    return rows


def normalized(rows):
    return [row['trace'] for row in rows]


def observe(rows, reference):
    pass


def documents_source_cases(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        observe(rows, expected is None)
        actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
