"""Session persistence and deferred ending through the periodic cache worker."""
from time import monotonic, sleep
from bson import BSON, Binary
from bulk_write_cases import raw_command
from session_metadata_cases import uid


def observe(rows, reference): pass


def session_background(addresses, client):
    expected = None
    for address in reversed(addresses):
        captures = []; actual = []
        sid = {'id': Binary(bytes([180])*16, 4)}
        def command(db, value):
            reply = raw_command(address, db, value)
            captures.append({'database': db, 'command': BSON.encode(value).hex(), 'reply': reply.raw.hex()})
            assert reply['ok'], dict(reply)
            return reply
        def record():
            rows = command('config', {'find': 'system.sessions', 'filter': {'_id': {'id': sid['id'], 'uid': uid}}})['cursor']['firstBatch']
            assert len(rows) <= 1
            return rows[0] if rows else None
        def eventually(predicate):
            stop = monotonic() + 30
            while monotonic() < stop:
                result = predicate()
                if result: return result
                sleep(.05)
            raise AssertionError('periodic session refresh did not reach the expected state')
        try:
            command('session_background', {'insert': 'rows', 'documents': [{'_id': n} for n in range(3)]})
            cursor = command('session_background', {'find': 'rows', 'batchSize': 0, 'lsid': sid})['cursor']['id']
            assert cursor
            row = eventually(record)
            assert row['_id'].raw == BSON.encode({'id': sid['id'], 'uid': uid})
            actual.append(('automatically persisted', True))
            previous = row['lastUse']
            sleep(.01)
            command('admin', {'ping': 1, 'lsid': sid})
            def refreshed():
                row = record()
                return row and row['lastUse'] > previous
            eventually(refreshed)
            actual.append(('activity refreshed', True))
            command('admin', {'endSessions': [sid]})
            eventually(lambda: record() is None)
            actual.append(('ending persisted', True))
            reply = raw_command(address, 'session_background', {'getMore': cursor, 'collection': 'rows', 'lsid': sid})
            captures.append({'expired_cursor_reply': reply.raw.hex()})
            assert reply['code'] == 43, dict(reply)
            actual.append(('ended cursor expired', True))
            command('admin', {'refreshSessions': [sid]})
            eventually(record)
            actual.append(('ended ID reusable', True))
        finally:
            command('session_background', {'dropDatabase': 1})
            command('admin', {'endSessions': [sid]})
            observe(captures, expected is None)
        if expected is not None: assert actual == expected, (actual, expected)
        expected = actual
    return len(actual)


def session_capacity(addresses, client):
    """Requires maxSessions=2 and disabled periodic refresh on both servers."""
    expected = None
    for address in reversed(addresses):
        captures = []; actual = []
        ids = [{'id': Binary(bytes([190+n])*16, 4)} for n in range(3)]
        def command(value):
            reply = raw_command(address, 'admin', value)
            captures.append({'command': BSON.encode(value).hex(), 'reply': reply.raw.hex()})
            return reply
        def success(value):
            reply = command(value); assert reply['ok'], dict(reply)
        try:
            success({'refreshLogicalSessionCacheNow': 1})
            success({'refreshSessions': ids[:2]})
            actual.append(('two active sessions', True))
            success({'ping': 1, 'lsid': ids[0]})
            actual.append(('existing ID still usable', True))
            reply = command({'refreshSessions': ids[2:]})
            assert reply['code'] == 261, dict(reply)
            actual.append(('capacity error', reply['code'], reply['codeName'], reply['errmsg']))
            success({'refreshLogicalSessionCacheNow': 1})
            success({'refreshSessions': ids[2:]})
            actual.append(('flush frees capacity', True))
        finally:
            success({'endSessions': ids})
            success({'refreshLogicalSessionCacheNow': 1})
            observe(captures, expected is None)
        if expected is not None: assert actual == expected, (actual, expected)
        expected = actual
    return len(actual)
