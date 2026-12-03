"""Standalone read-preference options and request validation precedence."""
from itertools import product
from bson import BSON, Decimal128, Int64
from aggregate_cases import compare
from bulk_write_cases import canonical, raw_command
from read_concern_cases import bases, values


def observe(rows, reference):
    """Runners retain exact commands and responses."""


def preferences():
    for number, value in enumerate(values()):
        yield ['outer', number], value
    for field in ['mode', 'tags', 'hedge', 'maxStalenessSeconds', '$_isPretargeted', 'unknown']:
        for number, value in enumerate(values()):
            yield [field, number], {'mode': 'secondary', field: value}
    tags = [[], [{}], [{}, {}], [{'dc': 'west'}], [{'dc': 1}], [{'dc': {}}],
            [{'dc': None}], [{'dc': ['west']}], [None], [1], ['west'], [[]],
            [{'$bad': 'x'}], [{'dc': 'west'}, {}]]
    stale = [-1, 0, 1, 89, 90, 91, 90.5, -.5, Int64(2**63-1),
             float('nan'), float('inf'), -float('inf'), float(2**63), -float(2**63), 1e30]
    stale += [Decimal128(value) for value in ['-1', '-0.5', '0', '1', '89.9', '90.5',
              'NaN', 'Infinity', '-Infinity', '9223372036854775807', '9223372036854775808', '1E1000']]
    hedge = [None, {}, {'enabled': None}, {'enabled': False}, {'enabled': True},
             {'enabled': 0}, {'enabled': 'x'}, {'unknown': False}]
    for mode in ['primary', 'primaryPreferred', 'secondary', 'secondaryPreferred', 'nearest']:
        yield [mode, 'default'], {'mode': mode}
        for number, value in enumerate(tags):
            yield [mode, 'tags', number], {'mode': mode, 'tags': value}
        for number, value in enumerate(stale):
            yield [mode, 'stale', number], {'mode': mode, 'maxStalenessSeconds': value}
        for number, value in enumerate(hedge):
            yield [mode, 'hedge', number], {'mode': mode, 'hedge': value}
        for value in [None, False, True]:
            yield [mode, 'pretargeted', value], {'mode': mode, '$_isPretargeted': value}
    for value in [{}, {'mode': 'bad'}, {'mode': 'secondary', 'unknown': 1},
                  {'mode': 'primary', 'tags': [{'dc': 'west'}], 'hedge': {}},
                  {'mode': 'primary', 'maxStalenessSeconds': 90, 'hedge': {'enabled': True}},
                  {'mode': 'primary', 'maxStalenessSeconds': 1, 'tags': [{'dc': 'west'}]},
                  {'mode': 'secondary', 'maxStalenessSeconds': -1, '$_isPretargeted': False}]:
        yield ['combined', str(value)], value


def commands():
    for base in bases():
        name = next(iter(base))
        yield [name, 'absent'], base
        for label, preference in preferences():
            yield [name, *label], {**base, '$readPreference': preference}


def read_preference_validation(addresses, client):
    expected = None
    for address in reversed(addresses):
        captures, actual, labels = [], [], []
        try:
            with client(address) as connection:
                database = connection.read_preference_validation
                for state in ['missing', 'empty', 'populated']:
                    connection.drop_database(database.name)
                    if state != 'missing':
                        database.create_collection('rows')
                    if state == 'populated':
                        database.rows.insert_many([{'_id': i, 'n': i} for i in range(3)])
                    for label, command in commands():
                        reply = raw_command(address, database.name, command)
                        captures.append({'case': [state, *label], 'command': BSON.encode(command).hex(),
                                         'reply': reply.raw.hex()})
                        actual.append(canonical(reply)); labels.append([state, *label])
                        cursor = reply.get('cursor', {})
                        if cursor.get('id'):
                            raw_command(address, database.name, {'killCursors': 'rows', 'cursors': [cursor['id']]})
                connection.drop_database(database.name)
        finally:
            observe(captures, expected is None)
        compare(actual, expected, labels)
        expected = actual
    return len(actual)


def phase_commands():
    preferences = [1, {'mode': 'bad'}, {'mode': 'secondary', 'maxStalenessSeconds': 1},
                   {'mode': 'secondary', 'tags': [{}]}]
    for base in bases():
        name = next(iter(base))
        options = [{'maxTimeMS': -1}, {'readConcern': 1}, {'readConcern': {'level': 'snapshot'}},
                   {'lsid': {}}, {'txnNumber': Int64(1)}, {'unknown': 1}, {'help': True},
                   {'apiVersion': '2'}, {'apiStrict': True}, {'apiVersion': '1', 'apiStrict': True},
                   {'help': 'x'}, {'collation': {'locale': 1}}, {'let': {'x': {'$bad': 1}}}]
        if name == 'find':
            options += [{'filter': 1}, {'filter': {'$bad': 1}}, {'batchSize': 'x'}]
        elif name == 'aggregate':
            options += [{'pipeline': 1}, {'pipeline': [{'$bad': 1}]}, {'cursor': 'x'}]
        else:
            options += [{'query': 1}, {'query': {'$bad': 1}}]
        if name == 'distinct':
            options += [{'key': 1}]
        for preference, option, reverse in product(preferences, options, [False, True]):
            fields = [('$readPreference', preference)] + list(option.items())
            if reverse:
                fields.reverse()
            command = dict(base)
            for key, value in fields:
                command.pop(key, None); command[key] = value
            yield [name, str(preference), str(option), reverse], command


def read_preference_phases(addresses, client):
    expected = None
    cases = list(phase_commands())
    for address in reversed(addresses):
        captures, actual = [], []
        try:
            for label, command in cases:
                reply = raw_command(address, 'read_preference_phases', command)
                captures.append({'case': label, 'command': BSON.encode(command).hex(), 'reply': reply.raw.hex()})
                actual.append(canonical(reply))
                cursor = reply.get('cursor', {})
                if cursor.get('id'):
                    raw_command(address, 'read_preference_phases', {'killCursors': 'rows', 'cursors': [cursor['id']]})
        finally:
            observe(captures, expected is None)
        compare(actual, expected, [label for label, _ in cases])
        expected = actual
    return len(cases)
