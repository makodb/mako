"""Unique-conversion violations retain index order, record order and BSON IDs."""
from itertools import product
from bson import BSON, Binary, Decimal128, Int64, ObjectId
from bulk_write_cases import raw_command
from view_creation_probe_v2 import normalized


def fixtures(shape):
    patterns = [{'key': 1}] * 7 + [{'a.x': 1}, {'key': 1, 'tag': -1}, {'a.x': 1, 'a.y': -1}]
    records = [
        [{'key': v} for v in [2, 1, 2, 1, 0, 0]],
        [{'key': v} for v in [0, 0.0, Int64(0), Decimal128('0.00'), 1, Decimal128('1')]],
        [{}, {'key': None}, {}, {'key': []}, {'key': []}, {'key': [None]}],
        [{'key': v} for v in ['z', 'a', 'z', 'a', '', '']],
        [{'key': v} for v in [Binary(b'a'), Binary(b'a'), Binary(b'b'), Binary(b'b'), Binary(b'a', 128), Binary(b'a', 128)]],
        [{'key': v} for v in [{'x': 1}, {'x': 1.0}, {'y': 1}, {'y': 1}, {'x': 1, 'y': 2}, {'y': 2, 'x': 1}]],
        [{'key': v} for v in [[0, 1, 1], [1, 2], [0, 2], [3, 3], [], []]],
        [{'a': v} for v in [[{'x': 0}, {'x': 1}], [{'x': 1}], {'x': 0}, {}, [], {'x': []}]],
        [{'key': v, 'tag': t} for v, t in [(0, 2), (0, 2), (0, 1), (0, 1), ([0, 1], 3), ([1, 2], 3)]],
        [{'a': v} for v in [[{'x': 0, 'y': 1}, {'x': 1, 'y': 2}], [{'x': 1, 'y': 2}], {'x': 0, 'y': 1}, {}, [], {'x': [], 'y': 0}]],
    ][shape]
    ids = ['z', Int64(7), {'id': 'nested'}, Binary(b'id'), ObjectId('000000000000000000000007'), 2]
    return patterns[shape], [{'_id': identity, **record} for identity, record in zip(ids, records, strict=True)]


def scenarios():
    yield from product(range(10), [1, -1], [False, True], [False, True], [False, True])


def capture(address, client, rows=None):
    if rows is None:
        rows = []
    with client(address) as connection:
        db = connection.index_unique_violations_probe
        for shape, direction, reverse, sparse, dry in scenarios():
            connection.drop_database(db.name)
            pattern, documents = fixtures(shape)
            pattern = {key: value * direction for key, value in pattern.items()}
            if reverse:
                documents.reverse()
            spec = {'key': pattern, 'name': 'candidate', 'sparse': sparse}
            command = {'collMod': 'rows', 'index': {'name': 'candidate', 'unique': True}, 'dryRun': dry}
            requests = [
                {'insert': 'rows', 'documents': documents},
                {'createIndexes': 'rows', 'indexes': [spec]},
                {'collMod': 'rows', 'index': {'name': 'candidate', 'prepareUnique': True}},
                command,
                {'listIndexes': 'rows', 'cursor': {}},
                {'find': 'rows', 'filter': {}, 'hint': 'candidate'},
                command,
            ]
            trace = [raw_command(address, db.name, request).raw.hex() for request in requests]
            rows.append({'case': [shape, direction, reverse, sparse, dry], 'request': BSON.encode(command).hex(), 'trace': trace})
        connection.drop_database(db.name)
    return rows


def index_unique_violations(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
