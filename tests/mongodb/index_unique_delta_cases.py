"""Prepared-key admission distinguishes exact retained values from new numeric encodings."""
from itertools import product
from bson import BSON, Decimal128, Int64
from bulk_write_cases import raw_command
from view_creation_probe_v2 import normalized


def values():
    return [0, Int64(0), 0.0, Decimal128('0'), None, None,
            [0, 1], [1, 0], [0, 1, 1], [0.0, 1], [Int64(0), 1], {}, 9]


def scenarios():
    yield from product(['int', 'double', 'decimal', 'array', 'compound'], range(13), [False, True], ['modify', 'replace'])


def capture(address, client, rows=None):
    if rows is None:
        rows = []
    with client(address) as connection:
        db = connection.index_unique_delta_probe
        for shape, value, prepared, mode in scenarios():
            connection.drop_database(db.name)
            original = {'int': 0, 'double': 0.0, 'decimal': Decimal128('0'), 'array': [0, 1], 'compound': 0}[shape]
            second = [0, 2] if shape == 'array' else original
            key = {'key': 1, **({'tag': 1} if shape == 'compound' else {})}
            setup = [{'insert': 'rows', 'documents': [{'_id': 0, 'key': original, 'tag': 0}, {'_id': 1, 'key': second, 'tag': 0}]}, {'createIndexes': 'rows', 'indexes': [{'key': key, 'name': 'candidate'}]}]
            if prepared:
                setup.append({'collMod': 'rows', 'index': {'name': 'candidate', 'prepareUnique': True}})
            if mode == 'modify':
                update = {'$unset': {'key': 1}} if value == 5 else {'$set': {'key': values()[value]}}
            else:
                update = {'_id': 0, 'tag': 0, 'payload': 1}
                if value != 5:
                    update['key'] = values()[value]
            command = {'update': 'rows', 'updates': [{'q': {'_id': 0}, 'u': update}]}
            trace = [raw_command(address, db.name, request).raw.hex() for request in setup]
            trace.extend(raw_command(address, db.name, request).raw.hex() for request in [command, {'find': 'rows', 'filter': {}, 'sort': {'_id': 1}}, {'collMod': 'rows', 'index': {'name': 'candidate', 'unique': True}, 'dryRun': True}])
            rows.append({'case': [shape, value, prepared, mode], 'request': BSON.encode(command).hex(), 'trace': trace})
        connection.drop_database(db.name)
    return rows


def index_unique_deltas(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
