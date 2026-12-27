"""Read preferences on originating reads and live cursor continuations."""
from itertools import product
from bson import BSON
from aggregate_cases import compare
from bulk_write_cases import canonical, raw_command


def observe(rows, reference):
    """Runners retain cursor histories, including rejected continuation requests."""


def read_preference_cursors(addresses, client):
    expected = None
    preferences = [None, False, {}, {'mode': 'bad'}, {'mode': 'primary'},
                   {'mode': 'secondary', 'tags': [{'dc': 'west'}]},
                   {'mode': 'primary', 'tags': [{'dc': 'west'}]},
                   {'mode': 'secondary', 'maxStalenessSeconds': 89},
                   {'mode': 'secondary', 'maxStalenessSeconds': 90},
                   {'mode': 'secondary', 'hedge': {'enabled': False}},
                   {'mode': 'primary', 'hedge': {'enabled': True}},
                   {'mode': 'secondary', '$_isPretargeted': False}]
    modes = ['primary', 'primaryPreferred', 'secondary', 'secondaryPreferred', 'nearest']
    cases = list(product(['find', 'aggregate'], modes, [0, 1], range(len(preferences))))
    database = 'read_preference_cursors'
    for address in reversed(addresses):
        captures, actual = [], []
        try:
            with client(address) as connection:
                connection.drop_database(database)
                connection[database].rows.insert_many([{'_id': i} for i in range(4)])
                for kind, mode, size, number in cases:
                    command = ({'find': 'rows', 'batchSize': size} if kind == 'find' else
                               {'aggregate': 'rows', 'pipeline': [], 'cursor': {'batchSize': size}})
                    preference = {'mode': mode}
                    if mode != 'primary':
                        preference.update(tags=[{'dc': 'west'}], maxStalenessSeconds=90, hedge={'enabled': False})
                    command.update(hint='_id_', **{'$readPreference': preference})
                    first = raw_command(address, database, command)
                    row = {'case': [kind, mode, size, number], 'command': BSON.encode(command).hex(), 'replies': [first.raw.hex()]}
                    captures.append(row)
                    assert first['ok'] and first['cursor']['id'], dict(first)
                    cursor = first['cursor']['id']
                    more = {'getMore': cursor, 'collection': 'rows', 'batchSize': 1, '$readPreference': preferences[number]}
                    row['continuation'] = BSON.encode(more).hex()
                    second = raw_command(address, database, more); row['replies'].append(second.raw.hex())
                    rest = raw_command(address, database, {'getMore': cursor, 'collection': 'rows', 'batchSize': 20})
                    row['replies'].append(rest.raw.hex())
                    actual.append([canonical(value) for value in [first, second, rest]])
                    final = rest.get('cursor', {})
                    if final.get('id'):
                        raw_command(address, database, {'killCursors': 'rows', 'cursors': [cursor['id']]})
                connection.drop_database(database)
        finally:
            observe(captures, expected is None)
        compare(actual, expected, cases); expected = actual
    return len(cases)
