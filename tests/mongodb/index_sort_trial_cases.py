"""Automatic sort trials retain buffered values and cursor EOF across batch boundaries.

The optional explain field is diagnostic evidence only. Comparisons retain all
command replies, BSON values, cursor liveness and batch boundaries in trace.
"""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from view_creation_probe_v2 import normalized

QUERIES = [{'key': {'$gte': 0}}, {'key': {'$gte': 1002}}, {'key': {'$lt': 2}}, {'key': 1}]


def scenarios():
    yield from product([4, 102], range(len(QUERIES)), [1, -1], [0, 2], ['find', 'aggregate'], [None, 'candidate', {'$natural': 1}], [0, 1])


def capture(address, client, rows=None):
    if rows is None:
        rows = []
    with client(address) as connection:
        db = connection.index_sort_trial_probe
        for count, query, direction, limit, kind, hint, batch in scenarios():
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'key': [i, i + 1000], 'aux': 0} for i in range(count)])
            db.rows.create_index('key', name='candidate')
            db.rows.create_index('aux', name='other')
            if kind == 'find':
                command = {'find': 'rows', 'filter': QUERIES[query], 'sort': {'key': direction}, 'batchSize': batch}
                if limit:
                    command['limit'] = limit
            else:
                pipeline = [{'$match': QUERIES[query]}, {'$sort': {'key': direction}}]
                if limit:
                    pipeline.append({'$limit': limit})
                command = {'aggregate': 'rows', 'pipeline': pipeline, 'cursor': {'batchSize': batch}}
            if hint is not None:
                command['hint'] = hint
            explanation = raw_command(address, db.name, {'explain': command, 'verbosity': 'allPlansExecution'}).raw.hex()
            opened = raw_command(address, db.name, command)
            trace = [opened.raw.hex()]
            cursor = BSON(opened.raw).decode().get('cursor', {})
            db.rows.update_many({}, {'$set': {'aux': 99}})
            for _ in range(count + 2):
                if not cursor.get('id'):
                    break
                reply = raw_command(address, db.name, {'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 1})
                trace.append(reply.raw.hex())
                cursor = BSON(reply.raw).decode().get('cursor', {})
            else:
                raise AssertionError('cursor did not close')
            rows.append({'case': [count, query, direction, limit, kind, hint, batch], 'request': BSON.encode(command).hex(), 'trace': trace, 'explain': explanation})
        connection.drop_database(db.name)
    return rows


def index_sort_trials(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
