"""Negotiated sessions, startup persistence, and real PyMongo session ownership."""
from copy import deepcopy
from datetime import datetime
from time import monotonic, sleep
from bson import BSON, Binary
from pymongo import MongoClient, monitoring
from pymongo.errors import InvalidOperation, OperationFailure
from bulk_write_cases import raw_command
from session_metadata_cases import uid


def observe(rows, reference): pass


def session_startup(addresses, client, timeout=30, disabled=False):
    expected = None
    for address in reversed(addresses):
        captures = []; actual = []
        def command(db, value):
            reply = raw_command(address, db, value)
            captures.append({'database': db, 'command': BSON.encode(value).hex(), 'reply': reply.raw.hex()})
            return reply
        for alias in ['hello', 'isMaster', 'ismaster']:
            reply = command('admin', {alias: 1})
            assert reply['ok'] and type(reply['logicalSessionTimeoutMinutes']) is int
            assert reply['logicalSessionTimeoutMinutes'] == timeout
            actual.append((alias, timeout))
        reply = command('admin', {'hello': 1, 'apiVersion': '2'})
        assert not reply['ok'] and 'logicalSessionTimeoutMinutes' not in reply
        actual.append(('failed hello', reply['code']))
        reply = command('admin', {'ping': 1})
        assert reply['ok'] and 'logicalSessionTimeoutMinutes' not in reply
        actual.append(('ping', True))
        deadline = monotonic()+5
        while True:
            reply = command('config', {'listCollections': 1, 'filter': {'name': 'system.sessions'}, 'nameOnly': True})
            assert reply['ok']
            present = bool(reply['cursor']['firstBatch'])
            if disabled:
                assert not present
                sleep(.2)
                assert not command('config', {'listCollections': 1, 'filter': {'name': 'system.sessions'}, 'nameOnly': True})['cursor']['firstBatch']
                break
            if present: break
            assert monotonic() < deadline, 'initial session refresh waited for its interval'
            sleep(.01)
        actual.append(('initial collection', present))
        reply = command('config', {'listIndexes': 'system.sessions'})
        if disabled:
            assert reply['code'] == 26, dict(reply)
            actual.append(('index absent', 26))
        else:
            assert reply['ok'], dict(reply)
            ttl = next(row for row in reply['cursor']['firstBatch'] if row['name'] == 'lsidTTLIndex')
            assert ttl.raw == BSON.encode({'v': 2, 'key': {'lastUse': 1}, 'name': 'lsidTTLIndex', 'expireAfterSeconds': timeout*60})
            actual.append(('TTL index', ttl.raw.hex()))
        observe(captures, expected is None)
        if expected is not None: assert actual == expected, (actual, expected)
        expected = actual
    return len(actual)


class Commands(monitoring.CommandListener):
    def __init__(self): self.events = []
    def started(self, event): self.events.append((event.command_name, deepcopy(event.command)))
    def succeeded(self, event): pass
    def failed(self, event): pass


def session_driver(addresses, client):
    """Run in the manual-refresh test-command profile, after raw session checks."""
    expected = None
    for address in reversed(addresses):
        events = Commands(); actual = []; captures = []; seen = set()
        connection = MongoClient('mongodb://'+address, directConnection=True, retryWrites=True,
            serverSelectionTimeoutMS=30000, socketTimeoutMS=30000, event_listeners=[events])
        def flush():
            reply = raw_command(address, 'admin', {'refreshLogicalSessionCacheNow': 1})
            captures.append({'flush': reply.raw.hex()}); assert reply['ok']
        def record(sid):
            reply = raw_command(address, 'config', {'find': 'system.sessions', 'filter': {'_id': {'id': sid['id'], 'uid': uid}}})
            captures.append({'record': reply.raw.hex()})
            return reply['cursor']['firstBatch']
        try:
            db = connection.session_driver; rows = db.rows
            db.drop_collection('rows')
            rows.insert_many([{'_id': n, 'n': n} for n in range(6)])
            before = len(events.events)
            assert [row['_id'] for row in rows.find().sort('_id', 1).batch_size(1)] == list(range(6))
            used = [(name, cmd) for name, cmd in events.events[before:] if name in ['find', 'getMore']]
            assert len(used) > 1 and all(cmd['lsid'] == used[0][1]['lsid'] for _, cmd in used)
            actual.append(('implicit cursor owns session', True))
            assert all('lsid' in cmd and 'txnNumber' not in cmd for name, cmd in events.events if name in ['insert', 'find', 'getMore'])
            actual.append(('standalone disables retryable writes', True))
            with connection.start_session(causal_consistency=True) as first, connection.start_session() as second:
                before = len(events.events); sid = first.session_id
                rows.create_index('n', name='n_idx', session=first)
                assert rows.update_one({'_id': 0}, {'$inc': {'n': 10}}, session=first).modified_count == 1
                assert len(list(db.list_collections(session=first))) == 1
                assert len(list(rows.list_indexes(session=first))) == 2
                cursor = rows.aggregate([{'$sort': {'_id': 1}}], batchSize=1, session=first)
                assert len(list(cursor)) == 6
                used = events.events[before:]
                assert all(cmd.get('lsid') == sid for name, cmd in used)
                actual.append(('explicit catalog write aggregate identity', True))
                a = rows.find(session=first).sort('_id', 1).batch_size(1)
                b = rows.find(session=second).sort('_id', -1).batch_size(1)
                assert next(a)['_id'] == 0 and next(b)['_id'] == 5
                assert next(a)['_id'] == 1 and next(b)['_id'] == 4
                a.close(); b.close()
                actual.append(('interleaved explicit cursor ownership', True))
                flush(); stored = record(sid)
                assert len(stored) == 1 and isinstance(stored[0]['lastUse'], datetime)
                actual.append(('driver session persisted', True))
                first.start_transaction()
                try:
                    rows.insert_one({'_id': 99}, session=first)
                    raise AssertionError('standalone accepted a transaction')
                except OperationFailure as error:
                    assert error.code == 20, error.details
                    actual.append(('standalone transaction', error.code))
                finally:
                    first.abort_transaction()
                assert rows.find_one({'_id': 99}) is None
                actual.append(('rejected transaction left no write', True))
            before = len(events.events)
            try:
                rows.find_one({}, session=first)
                raise AssertionError('ended driver session accepted')
            except InvalidOperation:
                assert len(events.events) == before
            actual.append(('ended session rejected by driver', True))
            for name, cmd in events.events:
                if 'lsid' in cmd: seen.add(cmd['lsid']['id'])
        finally:
            connection.drop_database('session_driver')
            connection.close()
            flush()
            for name, cmd in events.events:
                captures.append({'event': name, 'command': BSON.encode(cmd).hex()})
            observe(captures, expected is None)
        ended = [cmd for name, cmd in events.events if name == 'endSessions']
        assert ended and seen <= {sid['id'] for cmd in ended for sid in cmd['endSessions']}
        assert all(not record({'id': identifier}) for identifier in seen)
        actual.append(('client close ends pooled sessions', True))
        observe(captures, expected is None)
        if expected is not None: assert actual == expected, (actual, expected)
        expected = actual
    return len(actual)
