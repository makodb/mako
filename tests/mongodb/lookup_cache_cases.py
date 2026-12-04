"""Foreign collection changes between aggregate and getMore."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command


def cases():
    return product(['uncorrelated', 'unused_let', 'correlated_filter', 'correlated_project'], [False, True],
                   ['insert', 'delete', 'update', 'recreate'], [1])


def observe(rows, reference): pass


def capture(address, client):
    observations = []
    with client(address) as connection:
        db = connection.lookup_uncorrelated_cache
        for mode, indexed, action, size in cases():
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'key': 1} for i in range(40)])
            db.foreign.insert_many([{'_id': 10, 'key': 1}, {'_id': 11, 'key': 1}, {'_id': 12, 'key': 2}])
            if indexed: db.foreign.create_index('key', name='join_key')
            lookup = {'from': 'foreign', 'pipeline': [{'$sort': {'_id': 1}}], 'as': 'joined'}
            if mode != 'uncorrelated': lookup['let'] = {'x': '$key' if mode != 'correlated_project' else '$_id'}
            if mode == 'correlated_filter': lookup['pipeline'].insert(0, {'$match': {'$expr': {'$eq': ['$key', '$$x']}}})
            if mode == 'correlated_project': lookup['pipeline'].insert(0, {'$project': {'_id': 1, 'outer': '$$x'}})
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
                    [BSON.encode(document).hex() for document in batch]])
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


def lookup_uncorrelated_cache(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client); observe(rows, expected is None)
        if expected is not None:
            differences = [row['case'] for row, wanted in zip(rows, expected, strict=True) if row['trace'] != wanted['trace']]
            assert not differences, (len(differences), differences[:20])
        expected = rows
    return len(expected)
