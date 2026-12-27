"""Unique conversion, preparation, dry-run validation and combined option precedence."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from view_creation_probe_v2 import normalized

OPTIONS = [
    {}, {'unique': True}, {'unique': False}, {'prepareUnique': True}, {'prepareUnique': False},
    {'forceNonUnique': True}, {'forceNonUnique': False},
    {'unique': True, 'prepareUnique': True}, {'unique': True, 'prepareUnique': False},
    {'unique': True, 'forceNonUnique': True}, {'unique': True, 'forceNonUnique': False},
    {'prepareUnique': True, 'forceNonUnique': True},
    {'unique': True, 'hidden': True}, {'unique': True, 'expireAfterSeconds': 3},
    {'prepareUnique': True, 'hidden': True}, {'forceNonUnique': True, 'expireAfterSeconds': 3},
]


def scenarios():
    dry_runs = [False, True, None, 1, 'bad']
    for state, option, dry, reverse, strict in product(['missing', 'ready', 'prepared_duplicate', 'unique', 'view'], range(len(OPTIONS)), range(6), [False, True], [False, True]):
        index = {'name': 'candidate', **OPTIONS[option]}
        if reverse:
            index = dict(reversed(list(index.items())))
        command = {'collMod': 'rows', 'index': index}
        if dry:
            command['dryRun'] = dry_runs[dry - 1]
        if reverse:
            command = {'collMod': 'rows', **dict(reversed(list(command.items())[1:]))}
        if strict:
            command.update(apiVersion='1', apiStrict=True)
        yield [state, option, dry, reverse, strict], command


def capture(address, client, rows=None):
    if rows is None:
        rows = []
    with client(address) as connection:
        db = connection.index_unique_phase_probe
        for case, command in scenarios():
            connection.drop_database(db.name)
            state = case[0]
            setup = []
            if state in ['ready', 'prepared_duplicate', 'unique']:
                spec = {'key': {'key': 1}, 'name': 'candidate'}
                if state == 'unique':
                    spec['unique'] = True
                setup = [{'insert': 'rows', 'documents': [{'_id': 0, 'key': 0}, {'_id': 1, 'key': 0 if state == 'prepared_duplicate' else 1}]}, {'createIndexes': 'rows', 'indexes': [spec]}]
                if state == 'prepared_duplicate':
                    setup.append({'collMod': 'rows', 'index': {'name': 'candidate', 'prepareUnique': True}})
            if state == 'view':
                setup = [{'create': 'rows', 'viewOn': 'base', 'pipeline': []}]
            trace = [raw_command(address, db.name, request).raw.hex() for request in setup]
            trace.extend(raw_command(address, db.name, request).raw.hex() for request in [command, command, {'listIndexes': 'rows', 'cursor': {}}, {'find': 'rows', 'filter': {}, 'sort': {'_id': 1}}])
            rows.append({'case': case, 'request': BSON.encode(command).hex(), 'trace': trace})
        connection.drop_database(db.name)
    return rows


def index_unique_phases(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
