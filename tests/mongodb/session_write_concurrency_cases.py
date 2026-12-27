"""Session persistence while write selection and update expressions execute."""
from concurrent.futures import ThreadPoolExecutor
from time import monotonic
from bson import BSON, Binary
from bulk_write_cases import raw_command
from session_interrupt_cases import expensive_filter, wait_active
from session_metadata_cases import summary


def observe(rows, reference): pass


def session_write_concurrency(addresses, client):
    database = 'session_write_concurrent'
    query = expensive_filter()
    change = {'$set': {'changed': True}}
    pipeline = [{'$set': {'computed': {'$reduce': {'input': {'$range': [0, 4_000_000]},
        'initialValue': 0, 'in': {'$add': ['$$value', 1]}}}}}]
    commands = []
    for multi in [False, True]:
        commands.extend([
            (f'update_{multi}', database, {'update': 'rows', 'updates': [{'q': query, 'u': change, 'multi': multi}]}),
            (f'delete_{multi}', database, {'delete': 'rows', 'deletes': [{'q': query, 'limit': 0 if multi else 1}]}),
            (f'bulk_update_{multi}', 'admin', {'bulkWrite': 1, 'ops': [{'update': 0, 'filter': query, 'updateMods': change, 'multi': multi}], 'nsInfo': [{'ns': database+'.rows'}]}),
            (f'bulk_delete_{multi}', 'admin', {'bulkWrite': 1, 'ops': [{'delete': 0, 'filter': query, 'multi': multi}], 'nsInfo': [{'ns': database+'.rows'}]}),
            (f'pipeline_update_{multi}', database, {'update': 'rows', 'updates': [{'q': {}, 'u': pipeline, 'multi': multi}]}),
            (f'pipeline_bulk_{multi}', 'admin', {'bulkWrite': 1, 'ops': [{'update': 0, 'filter': {}, 'updateMods': pipeline, 'multi': multi}], 'nsInfo': [{'ns': database+'.rows'}]}),
        ])
    commands.extend([
        ('findAndModify_update', database, {'findAndModify': 'rows', 'query': query, 'update': change}),
        ('findAndModify_remove', database, {'findAndModify': 'rows', 'query': query, 'remove': True}),
        ('pipeline_findAndModify', database, {'findAndModify': 'rows', 'query': {}, 'update': pipeline}),
        ('pipeline_upsert', database, {'update': 'rows', 'updates': [{'q': {'_id': -1}, 'u': pipeline, 'upsert': True}]}),
    ])
    expected = None
    for address in reversed(addresses):
        actual = []; captures = []
        reference = expected is None
        try:
            seed = [{'_id': n, 'work': 1_000_000} for n in range(30)]
            assert raw_command(address, database, {'insert': 'rows', 'documents': seed})['ok']
            assert raw_command(address, 'admin', {'refreshLogicalSessionCacheNow': 1})['ok']
            with ThreadPoolExecutor(max_workers=1) as executor:
                for n, (kind, target, base) in enumerate(commands):
                    sid = {'id': Binary(bytes([140+n])*16, 4)}
                    command = {**base, 'lsid': sid}
                    pending = executor.submit(raw_command, address, target, command)
                    wait_active(address, pending, reference, sid=sid)
                    ended = raw_command(address, 'admin', {'endSessions': [sid]})
                    assert ended['ok']
                    started = monotonic()
                    flushed = raw_command(address, 'admin', {'refreshLogicalSessionCacheNow': 1})
                    elapsed = monotonic()-started
                    assert flushed['ok'], dict(flushed)
                    assert not pending.done(), (kind, dict(pending.result()))
                    # Persistence and a separate namespace write both finish
                    # while the original command continues its computation.
                    assert raw_command(address, database, {'insert': 'other', 'documents': [{'_id': kind}]})['ok']
                    assert not pending.done(), kind
                    killed = raw_command(address, 'admin', {'killSessions': [sid]})
                    reply = pending.result(timeout=30)
                    captures.append({'case': kind, 'database': target, 'command': BSON.encode(command).hex(),
                        'end': ended.raw.hex(), 'flush': flushed.raw.hex(), 'flush_seconds': elapsed,
                        'kill': killed.raw.hex(), 'reply': reply.raw.hex()})
                    assert killed['ok'] and reply['code'] == 11601, (kind, dict(reply))
                    actual.append(summary(reply))
            stored = raw_command(address, database, {'find': 'rows', 'sort': {'_id': 1}})['cursor']['firstBatch']
            assert [row.raw for row in stored] == [BSON.encode(row) for row in seed]
        finally:
            raw_command(address, database, {'dropDatabase': 1})
            observe(captures, reference)
        if expected is not None: assert actual == expected, (actual, expected)
        expected = actual
    return len(actual)
