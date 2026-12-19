"""Running commands, pinned cursors, interruption errors and post-kill reuse."""
from concurrent.futures import ThreadPoolExecutor
from time import monotonic, sleep
from bson import BSON, Binary
from bulk_write_cases import raw_command
from session_metadata_cases import summary


def observe(rows, reference): pass


def expensive_filter():
    return {'$expr': {'$eq': [{'$reduce': {'input': {'$range': [0, '$work']},
        'initialValue': 0, 'in': {'$add': ['$$value', 1]}}}, -1]}}


def wait_observed(address, pending, sid=None, cursor=None):
    stop = monotonic() + 10
    while monotonic() < stop and not pending.done():
        current = raw_command(address, 'admin', {'currentOp': 1, '$all': True})
        if any((op.get('command', {}).get('getMore') == cursor if cursor else
                op.get('lsid', {}).get('id') == sid['id']) for op in current.get('inprog', [])):
            break
        sleep(.01)
    else:
        raise AssertionError('operation did not become observable')
    sleep(.05)
    assert not pending.done(), dict(pending.result()) if pending.done() else None


def wait_active(address, pending, reference, sid=None, cursor=None):
    # Refresh and write-concurrency tests also exercise blocked storage
    # workers. Preserve their timing while kill tests observe currentOp.
    if reference:
        wait_observed(address, pending, sid, cursor)
    else:
        sleep(.15)
        assert not pending.done(), dict(pending.result()) if pending.done() else None


def session_interrupt_operations(addresses, client):
    expected = None
    query = expensive_filter()
    commands = [
        ('find', 'session_interrupt', {'find': 'rows', 'filter': query}),
        ('count', 'session_interrupt', {'count': 'rows', 'query': query}),
        ('distinct', 'session_interrupt', {'distinct': 'rows', 'key': '_id', 'query': query}),
        ('aggregate', 'session_interrupt', {'aggregate': 'rows', 'pipeline': [{'$match': query}], 'cursor': {}}),
        ('update', 'session_interrupt', {'update': 'rows', 'updates': [{'q': query, 'u': {'$set': {'changed': True}}, 'multi': True}]}),
        ('delete', 'session_interrupt', {'delete': 'rows', 'deletes': [{'q': query, 'limit': 0}]}),
        ('findAndModify', 'session_interrupt', {'findAndModify': 'rows', 'query': query, 'update': {'$set': {'changed': True}}}),
        ('bulkWrite', 'admin', {'bulkWrite': 1, 'ops': [{'update': 0, 'filter': query, 'updateMods': {'$set': {'changed': True}}, 'multi': True}], 'nsInfo': [{'ns': 'session_interrupt.rows'}]}),
    ]
    for address in reversed(addresses):
        actual = []; captures = []
        reference = expected is None
        try:
            rows = [{'_id': n, 'work': 1_000_000} for n in range(30)]
            assert raw_command(address, 'session_interrupt', {'insert': 'rows', 'documents': rows})['ok']
            with ThreadPoolExecutor(max_workers=1) as executor:
                for n, (name, database, base) in enumerate(commands):
                    sid = {'id': Binary(bytes([200+n])*16, 4)}
                    command = {**base, 'lsid': sid}
                    pending = executor.submit(raw_command, address, database, command)
                    wait_observed(address, pending, sid=sid)
                    started = monotonic()
                    killed = raw_command(address, 'admin', {'killSessions': [sid]})
                    reply = pending.result(timeout=30)
                    captures.append({'case': name, 'database': database, 'command': BSON.encode(command).hex(), 'kill_reply': killed.raw.hex(), 'reply': reply.raw.hex(), 'cancel_seconds': monotonic()-started})
                    assert killed['ok'] and reply['code'] == 11601, (dict(killed), dict(reply))
                    actual.append(summary(reply))
                    assert raw_command(address, 'admin', {'ping': 1, 'lsid': sid})['ok']
            stored = raw_command(address, 'session_interrupt', {'find': 'rows', 'sort': {'_id': 1}})['cursor']['firstBatch']
            assert [row.raw for row in stored] == [BSON.encode(row) for row in rows]
        finally:
            raw_command(address, 'session_interrupt', {'dropDatabase': 1})
            observe(captures, reference)
        if expected is not None: assert actual == expected, (actual, expected)
        expected = actual
    return len(actual)


def session_interrupt_cursors(addresses, client):
    expected = None
    for address in reversed(addresses):
        actual = []; captures = []
        reference = expected is None
        try:
            assert raw_command(address, 'session_interrupt_cursor', {'insert': 'rows', 'documents': [{'_id': n, 'work': 1_000_000} for n in range(30)]})['ok']
            with ThreadPoolExecutor(max_workers=1) as executor:
                for kind in ['session', 'cursor', 'anonymous_cursor', 'anonymous_kill_all']:
                    sid = {'id': Binary(bytes([220])*16, 4)} if kind in ['session', 'cursor'] else None
                    metadata = {'lsid': sid} if sid else {}
                    opened = raw_command(address, 'session_interrupt_cursor', {'find': 'rows', 'filter': expensive_filter(), 'batchSize': 0, **metadata})
                    cid = opened['cursor']['id']; assert cid
                    command = {'getMore': cid, 'collection': 'rows', **metadata}
                    pending = executor.submit(raw_command, address, 'session_interrupt_cursor', command)
                    wait_observed(address, pending, cursor=cid)
                    busy = raw_command(address, 'session_interrupt_cursor', command)
                    assert dict(busy) == {'ok': 0., 'errmsg': f'cursor id {cid} is already in use', 'code': 143, 'codeName': 'CursorInUse'}
                    started = monotonic()
                    unrelated = raw_command(address, 'admin', {'killSessions': [] if kind == 'anonymous_kill_all' else [{'id': Binary(bytes([230])*16, 4)}]})
                    unrelated_seconds = monotonic()-started
                    assert unrelated['ok'] and not pending.done(), kind
                    killer = {'killSessions': [sid]} if kind == 'session' else {'killCursors': 'rows', 'cursors': [cid]}
                    killed = raw_command(address, 'session_interrupt_cursor', killer)
                    reply = pending.result(timeout=30)
                    missing = raw_command(address, 'session_interrupt_cursor', command)
                    captures.append({'case': kind, 'open_reply': opened.raw.hex(), 'command': BSON.encode(command).hex(), 'busy': busy.raw.hex(), 'unrelated': unrelated.raw.hex(), 'unrelated_seconds': unrelated_seconds, 'kill_reply': killed.raw.hex(), 'reply': reply.raw.hex(), 'missing': missing.raw.hex()})
                    assert killed['ok'] and reply['code'] == (11601 if kind == 'session' else 237), (kind, dict(killed), dict(reply))
                    assert dict(missing) == {'ok': 0., 'errmsg': f'cursor id {cid} not found', 'code': 43, 'codeName': 'CursorNotFound'}
                    actual.append(summary(reply))
        finally:
            raw_command(address, 'session_interrupt_cursor', {'dropDatabase': 1})
            observe(captures, reference)
        if expected is not None: assert actual == expected, (actual, expected)
        expected = actual
    return len(actual)
