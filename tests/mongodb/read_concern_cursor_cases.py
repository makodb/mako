"""Originating read concerns, batching and rejected continuation metadata."""
from itertools import product
from bson import BSON, Timestamp
from aggregate_cases import compare
from bulk_write_cases import canonical, raw_command


def observe(rows, reference):
    """Runners retain the complete cursor histories."""


def read_concern_cursors(addresses, client):
    expected = None
    values = [None, False, {}, {'level': None}, {'level': 'local'}, {'level': 'available'},
              {'level': 'majority'}, {'level': 'snapshot'}, {'level': 'linearizable'},
              {'level': 'bad'}, {'afterClusterTime': Timestamp(1, 2)}, {'provenance': 'bad'}]
    cases = list(product(['find', 'aggregate'], ['local', 'available', 'majority'], [0, 1], range(len(values))))
    database = 'read_concern_cursors'
    for address in reversed(addresses):
        captured, actual = [], []
        with client(address) as connection:
            connection.drop_database(database)
            connection[database].rows.insert_many([{'_id': i} for i in range(4)])
            try:
                for kind, level, first_size, number in cases:
                    command = ({'find': 'rows', 'batchSize': first_size} if kind == 'find' else
                               {'aggregate': 'rows', 'pipeline': [], 'cursor': {'batchSize': first_size}})
                    command.update(readConcern={'level': level}, hint='_id_')
                    first = raw_command(address, database, command)
                    assert first['ok'] and first['cursor']['id'], dict(first)
                    cursor = first['cursor']['id']
                    continuation = {'getMore': cursor, 'collection': 'rows', 'batchSize': 1, 'readConcern': values[number]}
                    second = raw_command(address, database, continuation)
                    rest = raw_command(address, database, {'getMore': cursor, 'collection': 'rows', 'batchSize': 20})
                    captured.append({'case': [kind, level, first_size, number], 'command': BSON.encode(command).hex(),
                                     'continuation': BSON.encode(continuation).hex(),
                                     'replies': [reply.raw.hex() for reply in [first, second, rest]]})
                    actual.append([canonical(reply) for reply in [first, second, rest]])
                    final = rest.get('cursor', {})
                    if final.get('id'):
                        raw_command(address, database, {'killCursors': 'rows', 'cursors': [cursor]})
            finally:
                connection.drop_database(database)
                observe(captured, expected is None)
        compare(actual, expected, cases)
        expected = actual
    return len(cases)
