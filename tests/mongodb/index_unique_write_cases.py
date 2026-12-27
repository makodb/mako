"""Prepared unique indexes reject new conflicts while retaining existing rows."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from view_creation_probe_v2 import normalized


def seed(shape):
    key = {'key': 1}
    documents = [{'_id': 0, 'key': 0, 'tag': 0}, {'_id': 1, 'key': 1, 'tag': 0}]
    if shape == 'duplicate':
        documents[1]['key'] = 0
    if shape == 'arrays':
        documents[0]['key'] = [0, 1]
        documents[1]['key'] = [1, 2]
    if shape == 'compound':
        key['tag'] = 1
        documents[1]['key'] = 0
    return key, documents


def scenarios():
    for state, shape, operation in product(['ordinary', 'prepared', 'unprepared', 'converted'], ['clean', 'duplicate', 'arrays', 'compound'], range(10)):
        key, documents = seed(shape)
        original = documents[0]
        requests = [
            {'insert': 'rows', 'documents': [{'_id': 99, 'key': 0, 'tag': 0}]},
            {'insert': 'rows', 'documents': [{'_id': 99, 'key': 9, 'tag': 0}]},
            {'update': 'rows', 'updates': [{'q': {'_id': 0}, 'u': {'$set': {'payload': 1}}}]},
            {'update': 'rows', 'updates': [{'q': {'_id': 0}, 'u': {'$set': {'key': original['key']}}}]},
            {'update': 'rows', 'updates': [{'q': {'_id': 0}, 'u': {'$set': {'key': 0.0}}}]},
            {'update': 'rows', 'updates': [{'q': {'_id': 0}, 'u': {'$set': {'key': 9}}}]},
            {'update': 'rows', 'updates': [{'q': {'_id': 0}, 'u': {**original, 'payload': 2}}]},
            {'update': 'rows', 'updates': [{'q': {'_id': 99}, 'u': {'$set': {'key': 0, 'tag': 0}}, 'upsert': True}]},
            {'findAndModify': 'rows', 'query': {'_id': 0}, 'update': {'$set': {'payload': 3}}, 'new': True},
            {'update': 'rows', 'updates': [{'q': {}, 'u': {'$set': {'key': 9}}, 'multi': True}]},
        ]
        yield [state, shape, operation], requests[operation]


def capture(address, client, rows=None):
    if rows is None:
        rows = []
    with client(address) as connection:
        db = connection.index_unique_write_probe
        for case, command in scenarios():
            connection.drop_database(db.name)
            state, shape, _ = case
            key, documents = seed(shape)
            setup = [{'insert': 'rows', 'documents': documents},
                     {'createIndexes': 'rows', 'indexes': [{'key': key, 'name': 'candidate'}]}]
            if state != 'ordinary':
                setup.append({'collMod': 'rows', 'index': {'name': 'candidate', 'prepareUnique': True}})
            if state == 'unprepared':
                setup.append({'collMod': 'rows', 'index': {'name': 'candidate', 'prepareUnique': False}})
            if state == 'converted':
                setup.append({'collMod': 'rows', 'index': {'name': 'candidate', 'unique': True}})
            trace = [raw_command(address, db.name, request).raw.hex() for request in setup]
            trace.extend(raw_command(address, db.name, request).raw.hex() for request in [
                {'listIndexes': 'rows', 'cursor': {}}, command,
                {'find': 'rows', 'filter': {}, 'sort': {'_id': 1}},
                {'collMod': 'rows', 'index': {'name': 'candidate', 'unique': True}, 'dryRun': True}])
            rows.append({'case': case, 'request': BSON.encode(command).hex(), 'trace': trace})
        connection.drop_database(db.name)
    return rows


def index_unique_writes(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
