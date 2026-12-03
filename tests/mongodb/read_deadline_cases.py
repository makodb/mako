"""Read processing budgets and maxTimeMS validation against the pinned server."""
from datetime import datetime
from itertools import product
from bson import BSON, Binary, Code, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex, Timestamp
from aggregate_cases import compare
from bulk_write_cases import canonical, raw_command


def observe(rows, reference):
    """Runners retain exact command and reply BSON."""


def time_values():
    return [None, False, True, [], {}, '0', '60000', Binary(b'x'),
            ObjectId('012345678901234567890123'), Regex('a'), datetime(2020, 1, 1),
            Timestamp(1, 1), Code('1'), MinKey(), MaxKey(),
            -1, 0, 60000, Int64(-1), Int64(0), Int64(60000),
            Int64(2147483647), Int64(2147483648), Int64(2**63-1), Int64(-2**63),
            -1.0, -.5, -0.0, 60000.0, 60000.5, 2147483647.5, 2147483648.0,
            1e20, -1e20, float('nan'), float('inf'), -float('inf')] + [
                Decimal128(value) for value in ['-1', '-0.5', '0', '60000', '60000.5',
                    '2147483647', '2147483648', 'NaN', 'Infinity', '-Infinity', '1E1000', '-1E1000']]


def validation_commands():
    bases = [
        {'find': 'rows', 'batchSize': 0},
        {'aggregate': 'rows', 'pipeline': [], 'cursor': {'batchSize': 0}},
        {'count': 'rows'},
        {'distinct': 'rows', 'key': 'n'},
        {'getMore': Int64(500001), 'collection': 'rows'},
    ]
    for base in bases:
        name = next(iter(base))
        yield [name, 'absent'], base
        for number, value in enumerate(time_values()):
            yield [name, number], {**base, 'maxTimeMS': value}


def read_deadline_validation(addresses, client):
    expected = None
    for address in reversed(addresses):
        captured, actual, labels = [], [], []
        with client(address) as connection:
            for state in ['missing', 'empty', 'populated']:
                connection.drop_database('read_deadline_validation')
                database = connection.read_deadline_validation
                if state != 'missing':
                    database.create_collection('rows')
                if state == 'populated':
                    database.rows.insert_many([{'_id': i, 'n': i} for i in range(3)])
                for label, command in validation_commands():
                    reply = raw_command(address, database.name, command)
                    captured.append({'case': [state, *label], 'command': BSON.encode(command).hex(),
                                     'reply': reply.raw.hex()})
                    actual.append(canonical(reply))
                    labels.append([state, *label])
                    cursor = reply.get('cursor', {})
                    if cursor.get('id'):
                        raw_command(address, database.name, {'killCursors': 'rows', 'cursors': [cursor['id']]})
            connection.drop_database('read_deadline_validation')
        observe(captured, expected is None)
        compare(actual, expected, labels)
        expected = actual
    return len(actual)
