"""Prepared-index equivalence and conflicts during repeated createIndexes."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from view_creation_probe_v2 import normalized


def scenarios():
    yield from product(['ordinary', 'prepared', 'prepared_build', 'unique'], range(3), range(3), [False, True], [False, True], [False, True])


def capture(address, client, rows=None):
    if rows is None:
        rows = []
    with client(address) as connection:
        db = connection.index_unique_conflict_probe
        for state, prepared, unique, name, key, strict in scenarios():
            connection.drop_database(db.name)
            spec = {'key': {'key': 1}, 'name': 'candidate'}
            if state == 'prepared_build':
                spec['prepareUnique'] = True
            if state == 'unique':
                spec['unique'] = True
            requests = [{'insert': 'rows', 'documents': [{'_id': 0, 'key': 0}, {'_id': 1, 'key': 1}]}, {'createIndexes': 'rows', 'indexes': [spec]}]
            if state == 'prepared':
                requests.append({'collMod': 'rows', 'index': {'name': 'candidate', 'prepareUnique': True}})
            requested = {'key': {'key': -1 if key else 1}, 'name': 'other' if name else 'candidate'}
            if prepared:
                requested['prepareUnique'] = prepared == 2
            if unique:
                requested['unique'] = unique == 2
            command = {'createIndexes': 'rows', 'indexes': [requested]}
            if strict:
                command.update(apiVersion='1', apiStrict=True)
            requests.extend([command, command, {'listIndexes': 'rows', 'cursor': {}}])
            trace = [raw_command(address, db.name, request).raw.hex() for request in requests]
            rows.append({'case': [state, prepared, unique, name, key, strict], 'request': BSON.encode(command).hex(), 'trace': trace})
        connection.drop_database(db.name)
    return rows


def index_unique_conflicts(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
