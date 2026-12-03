"""Durable session activity, deferred ending, cursor expiry, and TTL-index repair."""
from datetime import datetime, timezone
from bson import BSON, Binary
from bulk_write_cases import raw_command
from session_metadata_cases import uid


def observe(rows, reference): pass


def session_cache_lifecycle(addresses, client):
    expected = None
    for address in reversed(addresses):
        captures = []; actual = []
        ids = [Binary(bytes([100+n])*16, 4) for n in range(3)]
        sid = {'id': ids[0]}
        custom = {'id': ids[0], 'uid': Binary(bytes([7])*32)}
        def command(db, value):
            reply = raw_command(address, db, value)
            captures.append({'database': db, 'command': BSON.encode(value).hex(), 'reply': reply.raw.hex()})
            return reply
        def ok(db, value):
            reply = command(db, value); assert reply['ok'], dict(reply); return reply
        def flush():
            return ok('admin', {'refreshLogicalSessionCacheNow': 1})
        def stored(session):
            identifier = {'id': session['id'], 'uid': session.get('uid', uid)}
            reply = ok('config', {'find': 'system.sessions', 'filter': {'_id': identifier}})
            rows = reply['cursor']['firstBatch']; assert len(rows) <= 1
            if rows:
                row = rows[0]; assert row['_id'].raw == BSON.encode(identifier)
                assert isinstance(row['lastUse'], datetime)
            return rows[0] if rows else None
        def opening(session):
            reply = ok('session_cache', {'find': 'rows', 'batchSize': 0, 'lsid': session})
            assert reply['cursor']['id'] and not reply['cursor']['firstBatch']
            return reply['cursor']['id']
        def more(cursor, session, expired):
            reply = command('session_cache', {'getMore': cursor, 'collection': 'rows', 'batchSize': 1, 'lsid': session})
            if expired:
                assert reply['code'] == 43, dict(reply)
            else:
                assert reply['ok'] and len(reply['cursor']['nextBatch']) == 1, dict(reply)
            actual.append(('expired' if expired else 'continued', bool(reply['ok'])))
        def erase(session):
            ok('config', {'delete': 'system.sessions', 'deletes': [{'q': {'_id': {'id': session['id'], 'uid': session.get('uid', uid)}}, 'limit': 1}]})
        try:
            flush()
            ok('config', {'delete': 'system.sessions', 'deletes': [{'q': {'_id.id': {'$in': ids}}, 'limit': 0}]})
            ok('session_cache', {'insert': 'rows', 'documents': [{'_id': n} for n in range(4)]})
            started = ok('session_cache', {'startSession': 1})
            assert started['timeoutMinutes'] == 30
            started_id = dict(started['id'])
            assert stored(started_id) is None
            before = datetime.now(timezone.utc).replace(tzinfo=None)
            before = before.replace(microsecond=before.microsecond // 1000 * 1000)
            flush(); row = stored(started_id)
            after = datetime.now(timezone.utc).replace(tzinfo=None)
            assert before <= row['lastUse'] <= after, (before, row['lastUse'], after)
            actual.append(('start persisted at flush', True))
            cursor = opening(sid); assert stored(sid) is None
            flush(); assert stored(sid) is not None
            actual.append(('cursor persisted', True))
            ok('admin', {'endSessions': [sid]})
            assert stored(sid) is not None
            more(cursor, sid, False)
            flush(); assert stored(sid) is None
            more(cursor, sid, True)
            ok('admin', {'refreshSessions': [sid]}); flush(); assert stored(sid) is not None
            actual.append(('ended ID reused', True))
            cursor = opening(sid); flush(); erase(sid); flush()
            more(cursor, sid, True)
            cursor = opening(sid); flush(); erase(sid)
            ok('admin', {'refreshSessions': [sid]}); flush()
            more(cursor, sid, False)
            a_cursor = opening(sid); b_cursor = opening(custom); flush()
            ok('admin', {'endSessions': [sid]}); flush()
            more(a_cursor, sid, True); more(b_cursor, custom, False)
            assert stored(sid) is None and stored(custom) is not None
            actual.append(('user digest separates sessions', True))
            child = {'id': ids[1], 'txnUUID': ids[2]}
            ok('admin', {'refreshSessions': [child]}); flush()
            row = stored({'id': ids[1]}); assert set(row['_id']) == {'id', 'uid'}
            actual.append(('child refresh persists parent', True))
            ok('config', {'dropIndexes': 'system.sessions', 'index': 'lsidTTLIndex'})
            ok('config', {'createIndexes': 'system.sessions', 'indexes': [{'key': {'lastUse': 1}, 'name': 'lsidTTLIndex', 'expireAfterSeconds': 5}]})
            flush()
            indexes = ok('config', {'listIndexes': 'system.sessions'})['cursor']['firstBatch']
            ttl = next(row for row in indexes if row['name'] == 'lsidTTLIndex')
            assert ttl.raw == BSON.encode({'v': 2, 'key': {'lastUse': 1}, 'name': 'lsidTTLIndex', 'expireAfterSeconds': 1800})
            actual.append(('TTL duration repaired', True))
        finally:
            command('session_cache', {'dropDatabase': 1})
            command('admin', {'endSessions': [sid, custom, {'id': ids[1]}]})
            flush()
            observe(captures, expected is None)
        if expected is not None: assert actual == expected, (actual, expected)
        expected = actual
    return len(actual)
