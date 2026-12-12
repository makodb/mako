"""Unique-conversion violation reports at MongoDB's eight MiB identifier limit."""
from itertools import product
import hashlib
from bson import BSON
from bulk_write_cases import raw_command
from view_creation_probe_v2 import normalized


def scenarios():
    yield from product(range(4), [False, True])


def records(shape):
    mib = 1024 * 1024
    lengths = [[4 * mib - 10] * 2, [4 * mib - 9] * 2, [9 * mib, 16], [2 * mib] * 5][shape]
    return [{'_id': str(i) + 'x' * (length - 1), 'key': 0 if shape != 3 or i < 2 else 1} for i, length in enumerate(lengths)]


def capture(address, client, rows=None):
    if rows is None:
        rows = []
    with client(address) as connection:
        db = connection.index_unique_resource_probe
        for shape, dry in scenarios():
            connection.drop_database(db.name)
            trace = []
            request_fingerprints = []
            def run(request):
                encoded = BSON.encode(request)
                request_fingerprints.append({'bytes': len(encoded), 'sha256': hashlib.sha256(encoded).hexdigest()})
                trace.append(raw_command(address, db.name, request).raw.hex())
            for document in records(shape):
                run({'insert': 'rows', 'documents': [document]})
            run({'createIndexes': 'rows', 'indexes': [{'key': {'key': 1}, 'name': 'candidate'}]})
            run({'collMod': 'rows', 'index': {'name': 'candidate', 'prepareUnique': True}})
            run({'collMod': 'rows', 'index': {'name': 'candidate', 'unique': True}, 'dryRun': dry})
            run({'listIndexes': 'rows', 'cursor': {}})
            rows.append({'case': [shape, dry], 'request_fingerprints': request_fingerprints, 'trace': trace})
        connection.drop_database(db.name)
    return rows


def index_unique_resources(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
