"""Prepared-key admission for signed zero, Decimal128 cohorts and NaN encodings."""
from itertools import product
import struct
from bson import BSON, Decimal128, Int64
from bulk_write_cases import raw_command
from view_creation_probe_v2 import normalized


def groups():
    return [
        [0, Int64(0), 0.0, -0.0, Decimal128('0'), Decimal128('-0'), Decimal128('0.00'), Decimal128('-0.00'), Decimal128('0E-6176')],
        [float('nan'), struct.unpack('<d', bytes.fromhex('010000000000f87f'))[0], float('-nan'), Decimal128('NaN'), Decimal128('-NaN'), Decimal128('sNaN')],
        [1, Int64(1), 1.0, Decimal128('1'), Decimal128('1.00')],
    ]


def scenarios():
    for group, values in enumerate(groups()):
        for old, new, array, replace in product(range(len(values)), range(len(values)), [False, True], [False, True]):
            yield group, old, new, array, replace


def capture(address, client, rows=None):
    if rows is None:
        rows = []
    with client(address) as connection:
        db = connection.index_unique_numeric_probe
        for group, old, new, array, replace in scenarios():
            connection.drop_database(db.name)
            original, incoming = groups()[group][old], groups()[group][new]
            if array:
                original, incoming = [original, 3], [incoming, 3]
            update = {'_id': 0, 'key': incoming, 'payload': 1} if replace else {'$set': {'key': incoming, 'payload': 1}}
            command = {'update': 'rows', 'updates': [{'q': {'_id': 0}, 'u': update}]}
            requests = [
                {'insert': 'rows', 'documents': [{'_id': 0, 'key': original}, {'_id': 1, 'key': original}]},
                {'createIndexes': 'rows', 'indexes': [{'key': {'key': 1}, 'name': 'candidate'}]},
                {'collMod': 'rows', 'index': {'name': 'candidate', 'prepareUnique': True}},
                command,
                {'find': 'rows', 'filter': {}, 'sort': {'_id': 1}},
                {'collMod': 'rows', 'index': {'name': 'candidate', 'unique': True}, 'dryRun': True},
            ]
            trace = [raw_command(address, db.name, request).raw.hex() for request in requests]
            rows.append({'case': [group, old, new, array, replace], 'request': BSON.encode(command).hex(), 'trace': trace})
        connection.drop_database(db.name)
    return rows


def index_unique_numerics(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
