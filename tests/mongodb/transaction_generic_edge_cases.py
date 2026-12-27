"""Duplicate metadata checks that distinguish BSON types from value constraints."""
from bson import Binary, Int64, Timestamp
from transaction_generic_cases import SID, rawdoc
from transaction_command_raw_cases import wire_command


def requests():
    timestamp = Timestamp(1, 1)
    op_time = {'ts': timestamp, 't': Int64(1)}
    signature = {'hash': Binary(bytes(20)), 'keyId': Int64(0)}
    clock = {'clusterTime': timestamp}
    # Each row duplicates a field after one valid instance. Include both wrong
    # BSON types and invalid values of the declared type, plus optional nulls.
    rows = [
        ((), 'clientOperationKey', SID['id'], [False, Binary(bytes(16)), Binary(b'x', 4)]),
        ((), 'lsid', SID, [False, {}, {'id': Binary(b'x', 4)}]),
        ((), '$clusterTime', clock, [False, {}, {'clusterTime': False}]),
        ((), '$db', 'admin', [False, '', 'a.b', 'a\0b', 'x'*64]),
        ((), 'apiVersion', '1', [False, '2']),
        ((), 'recoveryToken', {}, [False, {'unknown': 1}]),
        (('lsid',), 'id', SID['id'], [False, Binary(bytes(16)), Binary(b'x', 4)]),
        (('lsid',), 'uid', Binary(bytes(32)), [False, Binary(bytes(32), 4), Binary(b'x')]),
        (('lsid',), 'txnUUID', SID['id'], [False, Binary(bytes(16)), Binary(b'x', 4)]),
        (('lsid',), 'txnNumber', Int64(1), [False, 1, Int64(-1)]),
        (('$clusterTime',), 'signature', signature, [False, {}, {'hash': False}]),
        (('$clusterTime', 'signature'), 'hash', Binary(bytes(20)), [False, Binary(bytes(20), 4), Binary(b'x')]),
        (('$clusterTime', 'signature'), 'keyId', Int64(0), [False, 'bad', float('nan')]),
        (('readConcern',), 'level', 'local', [False, [], 'bad']),
        (('readConcern',), 'provenance', 'clientSupplied', [False, [], 'bad']),
        (('readConcern',), 'afterClusterTime', timestamp, [False, 'bad', Timestamp(0, 0)]),
        (('readConcern',), 'atClusterTime', timestamp, [False, 'bad', Timestamp(0, 0)]),
        (('readConcern',), 'afterOpTime', op_time, [False, {}, {'ts': False}]),
        (('readConcern', 'afterOpTime'), 'ts', timestamp, [False, [], Timestamp(0, 0)]),
        (('readConcern', 'afterOpTime'), 't', Int64(1), [False, [], 1, 1.5, Int64(-1)]),
        (('writeConcern',), 'j', False, ['bad', [], 1]),
        (('writeConcern',), 'fsync', False, ['bad', [], 1]),
        (('writeConcern',), 'provenance', 'clientSupplied', [False, [], 'bad']),
        (('writeConcern',), 'w', 1, [False, [], -1, 'bad']),
        (('writeConcern',), 'wtimeout', 0, [False, [], 2**40]),
        (('$readPreference',), 'mode', 'primary', [False, [], 'bad']),
        (('$readPreference',), 'tags', [], [False, {}, [1]]),
        (('$readPreference',), 'hedge', {'enabled': False}, [False, {}, {'unknown': 1}]),
        (('$readPreference',), 'maxStalenessSeconds', 0, [False, [], 1, 1.5, -1]),
        (('$readPreference',), '$_isPretargeted', True, ['bad', [], False]),
        (('$readPreference', 'hedge'), 'enabled', False, ['bad', [], True]),
    ]
    defaults = {
        ('lsid',): [('id', SID['id'])],
        ('$clusterTime',): [('clusterTime', timestamp)],
        ('$clusterTime', 'signature'): list(signature.items()),
        ('readConcern', 'afterOpTime'): list(op_time.items()),
        ('$readPreference',): [('mode', 'primary')],
    }
    for name in ['commitTransaction', 'abortTransaction']:
        for path, field, valid, invalid in rows:
            for second in invalid+[None]:
                for reverse in [False, True]:
                    values = [valid, second]
                    if reverse: values.reverse()
                    pairs = [(field, value) for value in values]
                    current = field
                    for size in range(len(path), 0, -1):
                        prefix = path[:size]
                        pairs = [(key, value) for key, value in defaults.get(prefix, []) if key != current]+pairs
                        field_outer = prefix[-1]
                        pairs = [(field_outer, rawdoc(pairs))]
                        current = field_outer
                    suffix = [] if path == () and field == '$db' else [('$db', 'admin')]
                    yield [name, list(path), field, str(second), reverse], rawdoc([(name, 1)]+pairs+suffix).raw
        for field in [name, 'comment', 'stmtId']:
            nested = rawdoc([('x', 1), ('x', False)])
            pairs = [(name, nested)] if field == name else [(name, 1), (field, nested)]
            yield [name, 'opaque duplicate', field], rawdoc(pairs+[('$db', 'admin')]).raw


def observe(rows, reference): pass


def transaction_generic_edges(addresses, client):
    cases = list(requests()); expected = None
    for address in reversed(addresses):
        rows = [{'case': label, 'command': command.hex(), 'reply': wire_command(address, command).hex()}
                for label, command in cases]
        observe(rows, expected is None)
        actual = [row['reply'] for row in rows]
        if expected is not None:
            differences = [(i, cases[i][0], actual[i], expected[i]) for i in range(len(cases)) if actual[i] != expected[i]]
            assert not differences, differences[:20]
        expected = actual
    return len(cases)
