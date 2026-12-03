"""Session persistence and cursor expiration while read expressions are running."""
from concurrent.futures import ThreadPoolExecutor
from time import monotonic
from bson import BSON, Binary
from bulk_write_cases import raw_command
from session_interrupt_cases import expensive_filter, wait_active
from session_metadata_cases import summary


def observe(rows, reference): pass


def session_refresh_concurrency(addresses, client):
    expected = None
    query = expensive_filter()
    first_commands = [
        ('find', {'find': 'rows', 'filter': query}),
        ('count', {'count': 'rows', 'query': query}),
        ('distinct', {'distinct': 'rows', 'key': '_id', 'query': query}),
        ('aggregate', {'aggregate': 'rows', 'pipeline': [{'$match': query}], 'cursor': {}}),
    ]
    for address in reversed(addresses):
        actual = []; captures = []
        reference = expected is None
        database = 'session_refresh_concurrent'
        try:
            # A 30-row scan can finish naturally while a control command is
            # delayed. Keep enough work to observe overlap. The raw-command
            # socket bounds failed runs; success still requires interruption.
            seed = [{'_id': n, 'value': n, 'work': 1_000_000} for n in range(3000)]
            assert raw_command(address, database, {'insert': 'rows', 'documents': seed})['ok']
            assert raw_command(address, database, {'createIndexes': 'rows', 'indexes': [{'key': {'value': 1}, 'name': 'value_1'}]})['ok']
            assert raw_command(address, 'admin', {'refreshLogicalSessionCacheNow': 1})['ok']
            with ThreadPoolExecutor(max_workers=1) as executor:
                for n, kind in enumerate(['natural', 'secondary', 'sort', 'aggregate', 'refresh', 'anonymous']):
                    sid = {'id': Binary(bytes([170+n])*16, 4)} if kind != 'anonymous' else None
                    metadata = {'lsid': sid} if sid else {}
                    command = {'find': 'rows', 'filter': query, 'batchSize': 0, **metadata}
                    if kind == 'secondary': command['hint'] = 'value_1'
                    if kind == 'sort': command['sort'] = {'work': -1, '_id': 1}
                    if kind == 'aggregate':
                        command = {'aggregate': 'rows', 'pipeline': [{'$match': query}], 'cursor': {'batchSize': 0}, **metadata}
                    opened = raw_command(address, database, command)
                    assert opened['ok'], (kind, dict(opened))
                    cid = opened['cursor']['id']; assert cid
                    more = {'getMore': cid, 'collection': 'rows', **metadata}
                    pending = executor.submit(raw_command, address, database, more)
                    wait_active(address, pending, reference, cursor=cid)
                    ended = None
                    if kind not in ['refresh', 'anonymous']:
                        ended = raw_command(address, 'admin', {'endSessions': [sid]})
                        assert ended['ok']
                    started = monotonic()
                    flushed = raw_command(address, 'admin', {'refreshLogicalSessionCacheNow': 1})
                    flush_seconds = monotonic() - started
                    assert flushed['ok'], dict(flushed)
                    persisted = None
                    if kind in ['refresh', 'anonymous']:
                        assert not pending.done(), (kind, dict(pending.result()))
                        # An unrelated ordinary write also proceeds while the
                        # cursor owns its snapshot, without invalidating it.
                        assert raw_command(address, database, {'insert': 'other', 'documents': [{'_id': kind}]})['ok']
                        if sid:
                            persisted = raw_command(address, 'config', {'find': 'system.sessions', 'filter': {'_id.id': sid['id']}})
                            assert len(persisted['cursor']['firstBatch']) == 1
                        assert not pending.done(), kind
                        assert raw_command(address, database, {'killCursors': 'rows', 'cursors': [cid]})['ok']
                    reply = pending.result(timeout=30)
                    missing = raw_command(address, database, more)
                    captures.append({'case': kind, 'command': BSON.encode(command).hex(), 'open': opened.raw.hex(),
                        'end': ended.raw.hex() if ended else None, 'flush': flushed.raw.hex(),
                        'flush_seconds': flush_seconds, 'persisted': persisted.raw.hex() if persisted else None,
                        'reply': reply.raw.hex(), 'missing': missing.raw.hex()})
                    assert reply['code'] == 237, (kind, dict(reply))
                    assert missing['code'] == 43, (kind, dict(missing))
                    actual.append(summary(reply))
                for n, (kind, base) in enumerate(first_commands):
                    sid = {'id': Binary(bytes([180+n])*16, 4)}
                    command = {**base, 'lsid': sid}
                    pending = executor.submit(raw_command, address, database, command)
                    wait_active(address, pending, reference, sid=sid)
                    ended = raw_command(address, 'admin', {'endSessions': [sid]})
                    assert ended['ok']
                    started = monotonic()
                    flushed = raw_command(address, 'admin', {'refreshLogicalSessionCacheNow': 1})
                    flush_seconds = monotonic() - started
                    assert flushed['ok'], dict(flushed)
                    # Ending removes persisted state and cursors, but does not
                    # interrupt an ordinary running command attached to the ID.
                    assert not pending.done(), (kind, dict(pending.result()))
                    killed = raw_command(address, 'admin', {'killSessions': [sid]})
                    reply = pending.result(timeout=30)
                    captures.append({'case': 'first_'+kind, 'command': BSON.encode(command).hex(),
                        'end': ended.raw.hex(), 'flush': flushed.raw.hex(), 'flush_seconds': flush_seconds,
                        'kill': killed.raw.hex(), 'reply': reply.raw.hex()})
                    assert killed['ok'] and reply['code'] == 11601, (kind, dict(reply))
                    actual.append(summary(reply))
        finally:
            raw_command(address, database, {'dropDatabase': 1})
            observe(captures, reference)
        if expected is not None: assert actual == expected, (actual, expected)
        expected = actual
    return len(actual)
