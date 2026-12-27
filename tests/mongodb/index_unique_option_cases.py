"""Unique-index option types, API restrictions, no-ops and write admission."""
from itertools import product
from bson import BSON, Decimal128, Int64
from bulk_write_cases import raw_command
from view_creation_probe_v2 import normalized


def scenarios():
    values = [True, False, None, 0, 1, -1, 0.5, Int64(1), Decimal128('NaN'), 'bad', {}]
    selectors = [{'name': 'candidate'}, {'keyPattern': {'key': 1}}, {'name': '_id_'}]
    states = ['missing', 'empty', 'ready', 'duplicate', 'prepared', 'prepared_duplicate', 'unique', 'view']
    for state, field, value, selector, strict in product(states, ['unique', 'prepareUnique', 'forceNonUnique'], range(len(values)), range(len(selectors)), [False, True]):
        command = {'collMod': 'rows', 'index': {**selectors[selector], field: values[value]}}
        if strict:
            command.update(apiVersion='1', apiStrict=True)
        yield [state, field, value, selector, strict], command


def capture(address, client, rows=None):
    if rows is None:
        rows = []
    with client(address) as connection:
        db = connection.index_unique_option_probe
        for case, command in scenarios():
            connection.drop_database(db.name)
            state = case[0]
            setup = []
            if state == 'empty':
                setup = [{'create': 'rows'}]
            if state in ['ready', 'duplicate', 'prepared', 'prepared_duplicate', 'unique']:
                duplicate = state in ['duplicate', 'prepared_duplicate']
                spec = {'key': {'key': 1}, 'name': 'candidate'}
                if state == 'unique':
                    spec['unique'] = True
                setup = [
                    {'insert': 'rows', 'documents': [{'_id': 0, 'key': 0}, {'_id': 1, 'key': 0 if duplicate else 1}]},
                    {'createIndexes': 'rows', 'indexes': [spec]}]
                if state in ['prepared', 'prepared_duplicate']:
                    setup.append({'collMod': 'rows', 'index': {'name': 'candidate', 'prepareUnique': True}})
            if state == 'view':
                setup = [{'create': 'rows', 'viewOn': 'base', 'pipeline': []}]
            trace = [raw_command(address, db.name, request).raw.hex() for request in setup]
            trace.extend(raw_command(address, db.name, request).raw.hex() for request in [
                command, command, {'listIndexes': 'rows', 'cursor': {}},
                {'insert': 'rows', 'documents': [{'_id': 99, 'key': 0}]},
                {'find': 'rows', 'filter': {}, 'sort': {'_id': 1}}])
            rows.append({'case': case, 'request': BSON.encode(command).hex(), 'trace': trace})
        connection.drop_database(db.name)
    return rows


def index_unique_options(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
