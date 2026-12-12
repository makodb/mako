"""Open cursors across index preparation, conversion and uniqueness removal."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from view_creation_probe_v2 import normalized


def scenarios():
    yield from product(['ordinary', 'prepared', 'unique'], ['find', 'aggregate'], [False, True], [False, True], [0, 1, 101], [1, -1], range(4))


def capture(address, client, rows=None):
    if rows is None:
        rows = []
    with client(address) as connection:
        db = connection.index_unique_cursor_probe
        for state, kind, multikey, hinted, batch, direction, mutation in scenarios():
            connection.drop_database(db.name)
            documents = [{'_id': i, 'key': [i, i + 10] if multikey else i} for i in range(4)]
            index = {'key': {'key': 1}, 'name': 'candidate'}
            if state == 'unique':
                index['unique'] = True
            setup = [{'insert': 'rows', 'documents': documents}, {'createIndexes': 'rows', 'indexes': [index]}]
            if state == 'prepared':
                setup.append({'collMod': 'rows', 'index': {'name': 'candidate', 'prepareUnique': True}})
            trace = [raw_command(address, db.name, request).raw.hex() for request in setup]
            if kind == 'find':
                command = {'find': 'rows', 'filter': {}, 'sort': {'key': direction}, 'batchSize': batch}
            else:
                command = {'aggregate': 'rows', 'pipeline': [{'$sort': {'key': direction}}], 'cursor': {'batchSize': batch}}
            if hinted:
                command['hint'] = 'candidate'
            opened = raw_command(address, db.name, command)
            trace.append(opened.raw.hex())
            cursor = BSON(opened.raw).decode().get('cursor', {})
            change = [{'prepareUnique': True}, {'prepareUnique': False}, {'unique': True}, {'forceNonUnique': True}][mutation]
            trace.append(raw_command(address, db.name, {'collMod': 'rows', 'index': {'name': 'candidate', **change}}).raw.hex())
            trace.append(raw_command(address, db.name, {'listIndexes': 'rows', 'cursor': {}}).raw.hex())
            for _ in range(10):
                if not cursor.get('id'):
                    break
                reply = raw_command(address, db.name, {'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 1})
                trace.append(reply.raw.hex())
                cursor = BSON(reply.raw).decode().get('cursor', {})
            else:
                raise AssertionError('cursor did not close')
            trace.append(raw_command(address, db.name, {'find': 'rows', 'filter': {}, 'sort': {'key': direction}, 'hint': 'candidate'}).raw.hex())
            rows.append({'case': [state, kind, multikey, hinted, batch, direction, mutation], 'request': BSON.encode(command).hex(), 'trace': trace})
        connection.drop_database(db.name)
    return rows


def index_unique_cursors(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
