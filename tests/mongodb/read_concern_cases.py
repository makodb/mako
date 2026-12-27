"""Collection read concerns and standalone validation against MongoDB 8.0."""
from datetime import datetime
from itertools import product
from bson import BSON, Binary, Code, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex, Timestamp
from aggregate_cases import compare
from bulk_write_cases import canonical, raw_command


def observe(rows, reference):
    """Runners retain exact command and reply BSON."""


def values():
    return [None, False, True, 0, 1, Int64(1), 1.5, Decimal128('1.5'), '', 'bad', [], {},
            Binary(b'x'), ObjectId('012345678901234567890123'), Regex('a'),
            datetime(2020, 1, 1), Timestamp(0, 0), Timestamp(1, 2), Code('1'), MinKey(), MaxKey()]


def concerns():
    for number, value in enumerate(values()):
        yield ['outer', number], value
    for field in ['level', 'provenance', 'afterClusterTime', 'atClusterTime', 'afterOpTime']:
        for number, value in enumerate(values()):
            yield [field, number], {field: value}
    for level in ['local', 'available', 'majority', 'snapshot', 'linearizable']:
        for other in [{}, {'afterClusterTime': Timestamp(1, 2)}, {'atClusterTime': Timestamp(1, 2)},
                      {'afterOpTime': {'ts': Timestamp(1, 2), 't': Int64(-1)}},
                      {'afterClusterTime': Timestamp(0, 0)}, {'atClusterTime': Timestamp(0, 0)},
                      {'afterClusterTime': Timestamp(1, 2), 'atClusterTime': Timestamp(1, 2)},
                      {'afterClusterTime': Timestamp(1, 2), 'afterOpTime': {'ts': Timestamp(1, 2), 't': Int64(0)}}]:
            yield [level, str(other)], {'level': level, **other}
        for provenance in ['clientSupplied', 'implicitDefault', 'customDefault', 'getLastErrorDefaults', 'internalWriteDefault']:
            yield [level, provenance], {'level': level, 'provenance': provenance}
    for field in ['ts', 't']:
        operands = values() + [-1, 2**63-1, Decimal128('NaN'), float('inf')]
        if field == 't':
            operands += [float('nan'), -float('inf'), float(2**63), -float(2**63), 1e30,
                         Decimal128('Infinity'), Decimal128('1E1000'),
                         Decimal128('9223372036854775807'), Decimal128('9223372036854775808'),
                         Decimal128('-9223372036854775808'), Decimal128('-9223372036854775809')]
        for number, value in enumerate(operands):
            nested = {'ts': Timestamp(1, 2), 't': Int64(0)}
            nested[field] = value
            yield ['afterOpTime', field, number], {'afterOpTime': nested}
    for value in [{}, {'ts': Timestamp(1, 2)}, {'t': Int64(0)}, {'unknown': 1},
                  {'ts': Timestamp(1, 2), 't': Int64(0), 'unknown': 1}]:
        yield ['afterOpTime structure', str(value)], {'afterOpTime': value}
    for value in [{'unknown': 1}, {'level': 'local', 'unknown': 1},
                  {'level': 'bad', 'unknown': 1}, {'unknown': 1, 'level': 'bad'}]:
        yield ['unknown', str(value)], value


def bases():
    return [{'find': 'rows', 'batchSize': 0},
            {'aggregate': 'rows', 'pipeline': [], 'cursor': {'batchSize': 0}},
            {'count': 'rows'}, {'distinct': 'rows', 'key': 'n'},
            {'getMore': Int64(500001), 'collection': 'rows'}]


def commands():
    for base in bases():
        name = next(iter(base))
        yield [name, 'absent'], base
        for label, concern in concerns():
            yield [name, *label], {**base, 'readConcern': concern}


def read_concern_validation(addresses, client):
    expected = None
    for address in reversed(addresses):
        captured, actual, labels = [], [], []
        with client(address) as connection:
            database = connection.read_concern_validation
            for state in ['missing', 'empty', 'populated']:
                connection.drop_database(database.name)
                if state != 'missing':
                    database.create_collection('rows')
                if state == 'populated':
                    database.rows.insert_many([{'_id': i, 'n': i} for i in range(3)])
                for label, command in commands():
                    reply = raw_command(address, database.name, command)
                    captured.append({'case': [state, *label], 'command': BSON.encode(command).hex(),
                                     'reply': reply.raw.hex()})
                    actual.append(canonical(reply))
                    labels.append([state, *label])
                    cursor = reply.get('cursor', {})
                    if cursor.get('id'):
                        raw_command(address, database.name, {'killCursors': 'rows', 'cursors': [cursor['id']]})
            connection.drop_database(database.name)
        observe(captured, expected is None)
        compare(actual, expected, labels)
        expected = actual
    return len(actual)


def phase_commands():
    for base in bases():
        name = next(iter(base))
        options = [{'maxTimeMS': -1}, {'writeConcern': {}}, {'lsid': {}},
                   {'txnNumber': Int64(1)}, {'unknown': 1}, {'help': True},
                   {'collation': {'locale': 1}}, {'let': {'x': {'$bad': 1}}}]
        if name == 'find':
            options += [{'filter': 1}, {'filter': {'$bad': 1}}, {'batchSize': 'x'}]
        elif name == 'aggregate':
            options += [{'pipeline': 1}, {'pipeline': [{'$bad': 1}]}, {'cursor': 'x'}]
        else:
            options += [{'query': 1}, {'query': {'$bad': 1}}]
        if name == 'distinct':
            options += [{'key': 1}]
        for concern, extra, reverse in product([1, {'level': 'bad'}, {'level': 'snapshot'},
                                                {'afterClusterTime': Timestamp(1, 2)}], options, [False, True]):
            fields = [('readConcern', concern)] + list(extra.items())
            if reverse:
                fields.reverse()
            command = dict(base)
            for key, value in fields:
                command.pop(key, None)
                command[key] = value
            yield [name, str(concern), str(extra), reverse], command


def read_concern_phases(addresses, client):
    expected = None
    cases = list(phase_commands())
    for address in reversed(addresses):
        captured, actual = [], []
        for label, command in cases:
            reply = raw_command(address, 'read_concern_phases', command)
            captured.append({'case': label, 'command': BSON.encode(command).hex(), 'reply': reply.raw.hex()})
            actual.append(canonical(reply))
            cursor = reply.get('cursor', {})
            if cursor.get('id'):
                raw_command(address, 'read_concern_phases', {'killCursors': 'rows', 'cursors': [cursor['id']]})
        observe(captured, expected is None)
        compare(actual, expected, [label for label, _ in cases])
        expected = actual
    return len(cases)
