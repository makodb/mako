"""View expansion, nested views and catalog changes between cursor batches."""
from itertools import product
from bson import BSON
from uuid import UUID
from bulk_write_cases import raw_command, canonical
from bson.raw_bson import RawBSONDocument

def pipelines():
    return [[], [{'$match': {'key': 1}}], [{'$sort': {'key': -1, '_id': 1}}],
        [{'$project': {'_id': 1, 'r': {'$type': {'$rand': {}}}}}]]

def scenarios():
    yield from product(range(4), [False, True], ['aggregate', 'find', 'lookup'],
        ['none', 'insert', 'drop_base', 'recreate_base', 'drop_view', 'recreate_view', 'modify_view', 'rename_base'], [0, 1, 101])

def observe(rows, reference):
    pass

def capture(address, client, rows=None):
    if rows is None:
        rows = []
    with client(address) as connection:
        db = connection.view_cursor_probe
        for index, nested, mode, action, first in scenarios():
            connection.drop_database(db.name)
            db.base.insert_many([{'_id': i, 'key': i % 2} for i in range(4)])
            db.outer.insert_many([{'_id': i} for i in range(4)])
            row = {'case': [index, nested, mode, action, first], 'setup': [], 'requests': [], 'replies': [], 'trace': [], 'mutations': []}
            rows.append(row)
            setup = [{'create': 'v', 'viewOn': 'base', 'pipeline': pipelines()[index]}]
            if nested:
                setup.append({'create': 'nested', 'viewOn': 'v', 'pipeline': [{'$set': {'nested': True}}]})
            failed = False
            for request in setup:
                reply = raw_command(address, db.name, request)
                row['setup'].append({'request': BSON.encode(request).hex(), 'reply': reply.raw.hex()})
                body = BSON(reply.raw).decode()
                if not body['ok']:
                    row['trace'].append(['error', body]); failed = True; break
            if failed:
                continue
            collection = 'nested' if nested else 'v'
            command = {'aggregate': collection, 'pipeline': [], 'cursor': {'batchSize': first}}
            if mode == 'find':
                command = {'find': collection, 'filter': {}, 'batchSize': first}
            elif mode == 'lookup':
                command = {'aggregate': 'outer', 'pipeline': [{'$sort': {'_id': 1}}, {'$lookup': {'from': collection, 'pipeline': [], 'as': 'joined'}}], 'cursor': {'batchSize': first}}
            cursor_id = None
            for step in range(32):
                row['requests'].append(BSON.encode(command).hex())
                reply = raw_command(address, db.name, command)
                row['replies'].append(reply.raw.hex())
                body = BSON(reply.raw).decode()
                if not body['ok']:
                    if body['code'] == 43:
                        assert cursor_id is not None and body['errmsg'] == f'cursor id {cursor_id} not found'
                        body['errmsg'] = 'cursor id <CURSOR_ID> not found'
                    if body['code']==175 and 'UUID ' in body['errmsg']:
                        prefix,identifier=body['errmsg'].rsplit('UUID ',1)
                        UUID(identifier)
                        body['errmsg']=prefix+'UUID <UUID>'
                    row['trace'].append(['error', body])
                    break
                cursor = body['cursor']; cursor_id = cursor['id']
                row['trace'].append([bool(cursor_id), cursor['ns'], [BSON.encode(doc).hex() for doc in cursor.get('firstBatch', cursor.get('nextBatch'))]])
                if step == 0:
                    mutations = []
                    if action == 'insert':
                        mutations = [(db.name, {'insert': 'base', 'documents': [{'_id': 9, 'key': 1}]})]
                    elif action in ['drop_base', 'recreate_base']:
                        mutations = [(db.name, {'drop': 'base'})]
                        if action == 'recreate_base':
                            mutations.append((db.name, {'insert': 'base', 'documents': [{'_id': 9, 'key': 1}]}))
                    elif action in ['drop_view', 'recreate_view']:
                        mutations = [(db.name, {'drop': 'v'})]
                        if action == 'recreate_view':
                            mutations.append((db.name, {'create': 'v', 'viewOn': 'base', 'pipeline': [{'$match': {'_id': 3}}]}))
                    elif action == 'modify_view':
                        mutations = [(db.name, {'collMod': 'v', 'viewOn': 'base', 'pipeline': [{'$match': {'_id': 3}}]})]
                    elif action == 'rename_base':
                        mutations = [('admin', {'renameCollection': db.name + '.base', 'to': db.name + '.renamed'})]
                    for database, request in mutations:
                        mutation = raw_command(address, database, request)
                        row['mutations'].append({'database': database, 'request': BSON.encode(request).hex(), 'reply': mutation.raw.hex()})
                if not cursor_id:
                    break
                command = {'getMore': cursor_id, 'collection': cursor['ns'].split('.', 1)[1], 'batchSize': max(1, first)}
            else:
                raise AssertionError(('cursor did not exhaust', row['case']))
        connection.drop_database(db.name)
    return rows

def normalized(rows):
    return [{'trace': row['trace'], 'mutations': [canonical(RawBSONDocument(bytes.fromhex(change['reply']))) for change in row['mutations']]} for row in rows]

def view_cursors(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client); observe(rows, expected is None); actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
