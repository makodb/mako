"""killSessions validation, identity matching, cursor cleanup and ID reuse."""
from itertools import product
from bson import BSON, Binary, Int64
from bulk_write_cases import raw_command
from session_lifecycle_cases import lifecycle_requests
from session_metadata_cases import a, b, uid, summary


def observe(rows, reference): pass


def requests():
    for label, command, database in lifecycle_requests():
        if label[0] == 'refreshSessions':
            command = dict(command)
            yield ['killSessions', *label[1:]], {'killSessions': command.pop('refreshSessions'), **command}, database
    identities = [None, {'id': a}, {'id': a, 'uid': Binary(bytes([5])*32)},
                  {'id': a, 'txnUUID': b}, {'id': a, 'txnNumber': Int64(1)},
                  {'id': a, 'txnUUID': b, 'txnNumber': Int64(1)}]
    options = [{}, {'txnNumber': Int64(0)}, {'txnNumber': Int64(-1)},
               {'autocommit': False}, {'startTransaction': False},
               {'startOrContinueTransaction': True}, {'txnRetryCounter': 0},
               {'txnNumber': Int64(0), 'autocommit': True, 'startTransaction': False},
               {'txnNumber': 0}, {'coordinator': True}]
    bodies = [[], None, [{'id': b}], [{'id': b, 'txnUUID': a}]]
    for i, o, p, help in product(range(len(identities)), range(len(options)), range(len(bodies)), [False, True]):
        command = {'killSessions': bodies[p], 'lsid': identities[i], **options[o], 'help': help}
        yield ['metadata', i, o, p, help], command, 'admin'


def session_kill_commands(addresses, client):
    expected = None
    for address in reversed(addresses):
        actual = []; captures = []
        for label, command, database in requests():
            reply = raw_command(address, database, command)
            actual.append(summary(reply))
            captures.append({'case': label, 'database': database, 'command': BSON.encode(command).hex(), 'reply': reply.raw.hex()})
        observe(captures, expected is None)
        if expected is not None:
            differences = [(captures[n]['case'], value, expected[n]) for n, value in enumerate(actual) if value != expected[n]]
            assert not differences, differences[:12]
        expected = actual
    return len(actual)


def session_kill_cursors(addresses, client):
    expected = None
    identities = [None, {'id': a}, {'id': b}, {'id': a, 'uid': uid}, {'id': a, 'uid': Binary(bytes([9])*32)}]
    targets = [[], [{'id': a}], [{'id': a, 'uid': uid}], [identities[4]], [{'id': a}, {'id': b}]]
    for address in reversed(addresses):
        actual = []; captures = []
        def command(database, value):
            reply = raw_command(address, database, value)
            captures.append({'database': database, 'command': BSON.encode(value).hex(), 'reply': reply.raw.hex()})
            return reply
        def ok(database, value):
            reply = command(database, value); assert reply['ok'], dict(reply); return reply
        try:
            ok('kill_cursors', {'insert': 'rows', 'documents': [{'_id': n, 'n': 5-n} for n in range(5)]})
            ok('kill_cursors', {'createIndexes': 'rows', 'indexes': [{'key': {'n': 1}, 'name': 'n_1'}]})
            openings = [
                ('find', {'find': 'rows', 'batchSize': 0}),
                ('secondary', {'find': 'rows', 'hint': 'n_1', 'batchSize': 0}),
                ('sorted', {'find': 'rows', 'sort': {'n': -1, '_id': 1}, 'batchSize': 0}),
                ('aggregate', {'aggregate': 'rows', 'pipeline': [], 'cursor': {'batchSize': 0}}),
                ('collections', {'listCollections': 1, 'cursor': {'batchSize': 0}}),
                ('indexes', {'listIndexes': 'rows', 'cursor': {'batchSize': 0}}),
                ('bulk', {'bulkWrite': 1, 'ops': [{'update': 0, 'filter': {'_id': 0}, 'updateMods': {'$set': {'n': 5}}}], 'nsInfo': [{'ns': 'kill_cursors.rows'}], 'errorsOnly': False, 'cursor': {'batchSize': 0}}),
            ]
            for (kind, base), target in product(openings, targets):
                database = 'admin' if kind == 'bulk' else 'kill_cursors'
                cursors = []
                for sid in identities:
                    opened = ok(database, {**base, **({'lsid': sid} if sid else {})})['cursor']
                    assert opened['id']; cursors.append((opened['id'], opened['ns'].split('.', 1)[1], sid))
                # A kill request's own lsid is ignored and does not protect a target.
                ok('admin', {'killSessions': target, 'lsid': {'id': a}, 'txnNumber': Int64(-1), 'autocommit': True})
                for cid, collection, sid in cursors:
                    more = {'getMore': cid, 'collection': collection, 'batchSize': 1, **({'lsid': sid} if sid else {})}
                    reply = command(database, more)
                    selected = sid is not None and (not target or any(sid['id'] == t['id'] and sid.get('uid', uid) == t.get('uid', uid) for t in target))
                    if selected: assert reply['code'] == 43, dict(reply)
                    else: assert reply['ok'] and reply['cursor']['nextBatch'], dict(reply)
                    actual.append((kind, bool(selected), bool(reply['ok'])))
                    ok(database, {'killCursors': collection, 'cursors': [cid]})
                # Killed session IDs remain usable for subsequent operations.
                opened = ok('kill_cursors', {'find': 'rows', 'batchSize': 0, 'lsid': {'id': a}})['cursor']
                continued = ok('kill_cursors', {'getMore': opened['id'], 'collection': 'rows', 'batchSize': 1, 'lsid': {'id': a}})
                assert continued['cursor']['nextBatch']
                ok('kill_cursors', {'killCursors': 'rows', 'cursors': [opened['id']]})
                actual.append((kind, 'reuse', True))
        finally:
            command('kill_cursors', {'dropDatabase': 1})
            observe(captures, expected is None)
        if expected is not None: assert actual == expected
        expected = actual
    return len(actual)


def session_kill_persistence(addresses, client):
    """Requires test commands and disabled periodic refresh on both servers."""
    expected = None
    for address in reversed(addresses):
        captures = []; actual = []
        target = {'id': Binary(bytes([240])*16, 4)}
        caller = {'id': Binary(bytes([241])*16, 4)}
        custom = {**target, 'uid': Binary(bytes([242])*32)}
        def command(database, value):
            reply = raw_command(address, database, value)
            captures.append({'database': database, 'command': BSON.encode(value).hex(), 'reply': reply.raw.hex()})
            assert reply['ok'], dict(reply)
            return reply
        def flush(): command('admin', {'refreshLogicalSessionCacheNow': 1})
        def stored(sid):
            rows = command('config', {'find': 'system.sessions', 'filter': {'_id': {'id': sid['id'], 'uid': sid.get('uid', uid)}}})['cursor']['firstBatch']
            assert len(rows) <= 1
            return rows[0].raw if rows else None
        try:
            flush()
            for sid in [target, custom]: command('admin', {'ping': 1, 'lsid': sid})
            flush(); before = [stored(sid) for sid in [target, custom]]; assert all(before)
            assert stored(caller) is None
            command('admin', {'killSessions': [target], 'lsid': caller})
            flush()
            assert [stored(sid) for sid in [target, custom]] == before
            actual.append(('kill preserves records and lastUse', True))
            assert stored(caller) is None
            actual.append(('caller is not vivified', True))
            command('admin', {'killSessions': []}); flush()
            assert [stored(sid) for sid in [target, custom]] == before
            actual.append(('kill-all preserves records', True))
            command('admin', {'endSessions': [target]})
            command('admin', {'killSessions': [target]}); flush()
            assert stored(target) is None and stored(custom) == before[1]
            actual.append(('kill does not cancel ending', True))
            command('admin', {'ping': 1, 'lsid': target}); flush()
            assert stored(target) is not None
            actual.append(('ended and killed ID can be reused', True))
        finally:
            command('admin', {'endSessions': [target, custom, caller]}); flush()
            observe(captures, expected is None)
        if expected is not None: assert actual == expected
        expected = actual
    return len(actual)
