"""TTL definition diagnostics, catalog normalization, conflicts, and real expiration."""
from contextlib import contextmanager, ExitStack
from datetime import datetime, timedelta
from itertools import product
import time
from bson import BSON, Decimal128, Int64
from bulk_write_cases import raw_command


def observe(rows, reference):
    """Focused runners can retain the raw request/reply evidence."""


def catalog(reply):
    # Command envelope fields have no ordering contract. The ordered BSON of
    # every index definition remains part of the comparison.
    cursor = reply['cursor']
    return reply['ok'], cursor['id'], cursor['ns'], [row.raw.hex() for row in cursor['firstBatch']]


def definitions():
    values = [None, False, True, 0, Int64(0), 1, 1.1, 1.9, -.1, -1,
              Int64(2147483647), Int64(2147483648), Int64(9223372036854775807),
              float('inf'), float('-inf'), float('nan'), Decimal128('1.9'),
              Decimal128('-.1'), Decimal128('2147483647.9'), Decimal128('NaN'),
              'off', '1', [], {}]
    for pattern, first, value in product(
            [{'n': 1}, {'n': -1}, {'n': 1, 'x': 1}, {'_id': 1}], [False, True], values):
        fields = {'key': pattern, 'name': 'ttl'}
        yield {'expireAfterSeconds': value, **fields} if first else {**fields, 'expireAfterSeconds': value}
    for direction, flags, first in product([1, -1], [
            {}, {'hidden': True}, {'sparse': True}, {'unique': True},
            {'background': False, 'unique': True, 'hidden': True, 'sparse': True},
            {'sparse': False, 'background': True}, {'v': 1}], [False, True]):
        fields = {'key': {'n': direction}, 'name': 'ttl', **flags}
        yield {'expireAfterSeconds': Decimal128('2.5'), **fields} if first else {**fields, 'expireAfterSeconds': 2.9}


def ttl_index_definitions(addresses, client):
    expected = None
    cases = list(definitions())
    for address in reversed(addresses):
        actual = []
        captures = []
        with client(address) as connection:
            for number, spec in enumerate(cases):
                database = 'ttl_definition_' + str(number)
                command = {'createIndexes': 'rows', 'indexes': [spec]}
                reply = raw_command(address, database, command)
                listing = raw_command(address, database, {'listIndexes': 'rows'})
                captures.append({'database': database, 'command': BSON.encode(command).hex(),
                                 'reply': reply.raw.hex(), 'indexes': listing.raw.hex()})
                # Creation errors are compared in full. A missing collection's
                # existing listIndexes wording is outside this definition check.
                indexes = catalog(listing) if reply['ok'] else None
                actual.append((reply.raw.hex(), indexes))
                connection.drop_database(database)
        observe(captures, expected is None)
        if expected is not None:
            differences = [(i, cases[i], value, expected[i]) for i, value in enumerate(actual) if value != expected[i]]
            assert not differences, differences
        expected = actual
    print('ttl_index_definitions', len(cases), 'passed', flush=True)
    return len(cases)


def ttl_index_conflicts(addresses, client):
    base = {'key': {'n': 1}, 'name': 'ttl'}
    variants = [base, base | {'expireAfterSeconds': 0}, base | {'expireAfterSeconds': 1},
                base | {'expireAfterSeconds': 1.9}, base | {'expireAfterSeconds': Decimal128('1.5')},
                base | {'expireAfterSeconds': 2}, base | {'expireAfterSeconds': 1, 'name': 'other'},
                base | {'expireAfterSeconds': 1, 'hidden': True}]
    cases = list(product(variants[:3], variants))
    expected = None
    for address in reversed(addresses):
        actual = []
        captures = []
        with client(address) as connection:
            for number, (before, after) in enumerate(cases):
                database = 'ttl_conflict_' + str(number)
                raw_command(address, database, {'createIndexes': 'rows', 'indexes': [before]})
                command = {'createIndexes': 'rows', 'indexes': [after]}
                reply = raw_command(address, database, command)
                listing = raw_command(address, database, {'listIndexes': 'rows'})
                captures.append({'database': database, 'command': BSON.encode(command).hex(),
                                 'reply': reply.raw.hex(), 'indexes': listing.raw.hex()})
                # Index conflict wording remains a tracked general index gap.
                result = reply.raw.hex() if reply['ok'] else (reply['code'], reply['codeName'])
                actual.append((result, catalog(listing)))
                connection.drop_database(database)
        observe(captures, expected is None)
        if expected is not None:
            differences = [(i, cases[i], value, expected[i]) for i, value in enumerate(actual) if value != expected[i]]
            assert not differences, differences
        expected = actual
    print('ttl_index_conflicts', len(cases), 'passed', flush=True)
    return len(cases)


@contextmanager
def ttl_clients(addresses, client, database, **settings):
    """Shorten only the test interval. Restore all settings on exit."""
    with ExitStack() as stack:
        connections = []
        for address in addresses:
            connection = stack.enter_context(client(address))
            connections.append(connection)
            for key, value in {"ttlMonitorSleepSecs": 1, **settings}.items():
                old = connection.admin.command({"setParameter": 1, key: value})["was"]
                stack.callback(connection.admin.command, {"setParameter": 1, key: old})
            stack.callback(connection.drop_database, database)
        yield connections


def metrics(connection):
    return connection.admin.command({"serverStatus": 1, "none": True, "metrics": 1})["metrics"]["ttl"]


def ttl_expiration(addresses, client):
    old = datetime.now() - timedelta(days=1)
    future = datetime.now() + timedelta(days=1)
    rows = [
        {'_id': 0, 'a': {'t': old}}, {'_id': 1, 'a': {'t': future}},
        {'_id': 2, 'a': {'t': [future, old, old]}},
        {'_id': 3, 'a': [{'t': future}, {'t': old}]},
        {'_id': 4, 'a': {'t': ['old', 0, old]}},
        {'_id': 5, 'a': {'t': None}}, {'_id': 6}, {'_id': 7, 'a': {'t': []}},
        {'_id': 8, 'a': {'t': [[old]]}}, {'_id': 9, 'a': {'t': 0}},
        {'_id': 10, 'a': {'t': '1960-01-01'}},
    ] + [{'_id': n, 'a': {'t': old}} for n in range(11, 111)]
    survivors = [1, 5, 6, 7, 8, 9, 10]
    names = ['ascending', 'descending', 'hidden_sparse']
    with ttl_clients(addresses, client, "ttl_expiration", ttlMonitorEnabled=False,
                     ttlIndexDeleteTargetDocs=8, ttlMonitorSubPassTargetSecs=0) as connections:
        before = [metrics(connection) for connection in connections]
        for connection in connections:
            database = connection.ttl_expiration
            for name, direction, options in zip(names, [1, -1, -1], [{}, {}, {'hidden': True, 'sparse': True}]):
                collection = database[name]
                collection.insert_many([{**row, 'tag': row['_id']} for row in rows])
                collection.create_index('tag', name='tag', unique=True)
                collection.create_index([('a.t', direction)], name='ttl', expireAfterSeconds=1, **options)
        # Let a full interval pass with the monitor disabled.
        time.sleep(1.25)
        for connection in connections:
            for name in names:
                assert connection.ttl_expiration[name].count_documents({}) == len(rows)
            assert connection.admin.command({"setParameter": 1, "ttlMonitorEnabled": True})["was"] is False
        deadline = time.monotonic() + 30
        pending = {(engine, name) for engine in range(len(connections)) for name in names}
        captures = []
        while pending and time.monotonic() < deadline:
            for engine, name in list(pending):
                collection = connections[engine].ttl_expiration[name]
                ids = sorted(row['_id'] for row in collection.find({}, {'_id': 1}))
                if ids == survivors:
                    pending.remove((engine, name))
                    captures.append({'engine': engine, 'collection': name, 'survivors': ids})
                else:
                    assert set(survivors).issubset(ids), (engine, name, ids)
            if pending:
                time.sleep(.25)
        observe(captures, False)
        assert not pending, ('expiration did not finish', pending)
        for connection, initial in zip(connections, before, strict=True):
            while time.monotonic() < deadline:
                after = metrics(connection)
                if (after["passes"] > initial["passes"] and after["subPasses"] > initial["subPasses"]
                        and after["deletedDocuments"] - initial["deletedDocuments"] >=
                        len(names) * (len(rows) - len(survivors))):
                    break
                time.sleep(.05)
            else:
                raise AssertionError((initial, metrics(connection)))
            for name in names:
                collection = connection.ttl_expiration[name]
                # Expiration must release unique index entries and identifiers.
                collection.insert_one({'_id': 0, 'tag': 0, 'a': {'t': future}})
                assert collection.find_one({'tag': 0}, hint='tag')['_id'] == 0
                assert collection.count_documents({}) == len(survivors) + 1
                assert collection.count_documents({}, hint='tag') == len(survivors) + 1
    return len(names) * 6 + 4
