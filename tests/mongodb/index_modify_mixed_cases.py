"""Combined index changes validate before committing either catalog option."""
from itertools import product
from bson import BSON, Decimal128
from bulk_write_cases import raw_command
from view_creation_probe_v2 import normalized


def scenarios():
    pairs = [(True, 10), (False, 10), (True, 60), (False, None),
             (True, -1), ('bad', 10), ('bad', -1), (True, 'bad'),
             ('bad', 'bad'), (True, Decimal128('1.5'))]
    for state, selection, pair, reverse in product(
            ['missing', 'ready', 'hidden', 'ttl', 'compound', 'view'],
            ['candidate', '_id_', 'missing'], range(len(pairs)), [False, True]):
        hidden, expiry = pairs[pair]
        fields = [('hidden', hidden), ('expireAfterSeconds', expiry)]
        if reverse:
            fields.reverse()
        yield [state, selection, pair, reverse], {
            'collMod': 'rows', 'index': {'name': selection, **dict(fields)}}


def capture(address, client, rows=None):
    if rows is None:
        rows = []
    with client(address) as connection:
        db = connection.index_modify_mixed_probe
        for case, command in scenarios():
            connection.drop_database(db.name)
            state = case[0]
            setup = []
            if state in ['ready', 'hidden', 'ttl', 'compound']:
                spec = {'key': {'key': 1}, 'name': 'candidate'}
                if state == 'hidden':
                    spec['hidden'] = True
                if state == 'ttl':
                    spec['expireAfterSeconds'] = 60
                if state == 'compound':
                    spec['key']['other'] = 1
                setup = [
                    {'insert': 'rows', 'documents': [{'_id': 0, 'key': 0, 'other': 0}]},
                    {'createIndexes': 'rows', 'indexes': [spec]}]
            if state == 'view':
                setup = [{'create': 'rows', 'viewOn': 'base', 'pipeline': []}]
            trace = [raw_command(address, db.name, request).raw.hex() for request in setup]
            trace.extend(raw_command(address, db.name, request).raw.hex() for request in [
                command, command, {'listIndexes': 'rows', 'cursor': {}},
                {'find': 'rows', 'filter': {'key': 0}, 'hint': 'candidate'}])
            rows.append({'case': case, 'request': BSON.encode(command).hex(), 'trace': trace})
        connection.drop_database(db.name)
    return rows


def index_modify_mixed(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
