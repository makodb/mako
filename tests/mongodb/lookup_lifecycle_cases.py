"""Foreign collection changes between aggregate and getMore."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from lookup_cases import normalized_document


def cases():
    return product(['basic', 'pipeline_empty', 'pipeline_sort'], [False, True],
                   ['insert', 'delete', 'update', 'drop', 'recreate', 'drop_index'], [0, 1, 3])


def observe(rows, reference): pass


def capture(address, client):
    observations = []
    with client(address) as connection:
        db = connection.lookup_lifecycle
        for mode, indexed, action, size in cases():
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'key': 1} for i in range(40)])
            db.foreign.insert_many([{'_id': 10, 'key': 1}, {'_id': 11, 'key': 1}, {'_id': 12, 'key': 2}])
            if indexed: db.foreign.create_index('key', name='join_key')
            lookup = {'from': 'foreign', 'localField': 'key', 'foreignField': 'key', 'as': 'joined'}
            if mode != 'basic': lookup['pipeline'] = [] if mode == 'pipeline_empty' else [{'$sort': {'_id': 1}}]
            command = {'aggregate': 'rows', 'pipeline': [{'$lookup': lookup}], 'cursor': {'batchSize': size}}
            row = {'case': [mode, indexed, action, size], 'command': BSON.encode(command).hex(), 'replies': [], 'trace': []}
            observations.append(row); current = command
            for step in range(12):
                reply = raw_command(address, db.name, current); row['replies'].append(reply.raw.hex())
                decoded = BSON(reply.raw).decode()
                if not decoded['ok']:
                    row['trace'].append(['error', decoded]); break
                cursor = decoded['cursor']; batch = cursor.get('firstBatch', cursor.get('nextBatch'))
                row['trace'].append([bool(cursor['id']), cursor['ns'],
                    [normalized_document(document, [] if mode == 'pipeline_sort' else ['joined']) for document in batch]])
                if step == 0:
                    if action == 'insert': db.foreign.insert_one({'_id': 13, 'key': 1})
                    elif action == 'delete': db.foreign.delete_one({'_id': 10})
                    elif action == 'update': db.foreign.update_one({'_id': 10}, {'$set': {'key': 2}})
                    elif action in ['drop', 'recreate']:
                        db.foreign.drop()
                        if action == 'recreate': db.foreign.insert_one({'_id': 13, 'key': 1})
                    elif indexed: db.foreign.drop_index('join_key')
                if not cursor['id']: break
                current = {'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 10}
            else: raise AssertionError(('cursor did not exhaust', row['case']))
        connection.drop_database(db.name)
    return observations


def lookup_lifecycle(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client); observe(rows, expected is None)
        if expected is not None:
            differences = [row['case'] for row, wanted in zip(rows, expected, strict=True) if row['trace'] != wanted['trace']]
            assert not differences, (len(differences), differences[:20])
        expected = rows
    return len(expected)
