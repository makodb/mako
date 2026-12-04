"""Connection address diagnostics and ordered command validation."""
import socket
import struct
from itertools import product

from bson import BSON, Binary, Int64
from connection_diagnostic_cases import requests


def observe(rows, reference): pass


def exchange(address, encoded, row):
    host, port = address.rsplit(':', 1)
    with socket.create_connection((host, int(port)), timeout=30) as wire, wire.makefile('rb') as reader:
        peer = wire.getsockname()
        row['peer'] = list(peer)
        body = b'\0'*5 + encoded
        sent = struct.pack('<iiii', len(body)+16, 1, 0, 2013) + body
        row['sent'] = sent.hex()
        wire.sendall(sent)
        header = reader.read(16)
        row['header'] = header.hex()
        assert len(header) == 16
        size, _, response, opcode = struct.unpack('<iiii', header)
        assert response == 1 and opcode == 2013 and 21 <= size <= 48_000_000
        body = reader.read(size-16)
        row['body'] = body.hex()
        assert len(body) == size-16 and body[:5] == b'\0'*5
        reply = body[5:]
        row['reply'] = reply.hex()
        if reply[4:].startswith(b'\x02you\0'):
            value = BSON(reply).decode()
            assert value == {'you': f'{peer[0]}:{peer[1]}', 'ok': 1.0}, value
            assert list(value) == ['you', 'ok']
            # The ephemeral port differs between endpoints. Assert the actual
            # socket address before normalizing that one successful field.
            value['you'] = '<observed-client-address>'
            reply = BSON.encode(value)
        row['normalized'] = reply.hex()
        return row['normalized']


def whatsmyuri_cases(addresses, client):
    cases = list(requests(('whatsmyuri',)))
    expected = None
    for address in reversed(addresses):
        rows, actual = [], []
        try:
            for label, command in cases:
                row = {'case': label, 'command': command.hex()}
                rows.append(row)
                actual.append(exchange(address, command, row))
        finally:
            observe(rows, expected is None)
        if expected is not None:
            differences = [(cases[i][0], got, expected[i]) for i, got in enumerate(actual)
                           if got != expected[i]]
            assert len(actual) == len(expected) and not differences, differences[:20]
        expected = actual
    return len(cases)


def whatsmyuri_wire(addresses, client):
    from aggregate_cases import compare
    from compression_cases import summary
    from compression_wire import connection, compressed, document, receive
    from connection_diagnostic_wire_cases import requests as wire_requests
    from transaction_generic_wire_cases import frame
    cases = list(wire_requests(('whatsmyuri',)))
    for algorithm, flags, fields in product([1, 2, 3], [0, 1, 2, 3], [
            {}, {'help': True}, {'readConcern': {'level': 'majority'}},
            {'lsid': {'id': Binary(bytes([237])*16, 4)}, 'txnNumber': Int64(1)}]):
        name = {1: 'snappy', 2: 'zlib', 3: 'zstd'}[algorithm]
        hello = document({'hello': 1, 'compression': [name], '$db': 'admin'}, request_id=2)
        query = frame(BSON.encode({'whatsmyuri': 1, **fields, '$db': 'admin'}), flags)
        cases.append(([name, flags, str(fields)], hello + compressed(query, algorithm)))
    expected = None
    for address in reversed(addresses):
        captures, actual = [], []
        try:
            for label, encoded in cases:
                row = {'case': label, 'responses': []}
                captures.append(row)
                with connection(address) as wire, wire.makefile('rb') as reader:
                    peer = wire.getsockname()
                    row['peer'] = list(peer)
                    sent = (encoded + document({'whatsmyuri': 1, '$db': 'sample'}, request_id=9998)
                            + document({'ping': 1, '$db': 'admin'}, request_id=9999))
                    row['sent'] = sent.hex()
                    wire.sendall(sent)
                    replies = []
                    while True:
                        reply = receive(reader)
                        assert reply is not None, row
                        row['responses'].append(reply)
                        value = summary(reply)
                        raw = bytes.fromhex(value['reply'])
                        if raw[4:].startswith(b'\x02you\0'):
                            body = BSON(raw).decode()
                            assert body == {'you': f'{peer[0]}:{peer[1]}', 'ok': 1.0}, body
                            assert list(body) == ['you', 'ok']
                            body['you'] = '<observed-client-address>'
                            value['reply'] = BSON.encode(body).hex()
                        replies.append(value)
                        if reply['response_to'] == 9999:
                            assert BSON(raw).decode() == {'ok': 1.0}
                            break
                    assert any(reply['response_to'] == 9998 for reply in replies)
                    actual.append(replies)
        finally:
            observe(captures, expected is None)
        compare(actual, expected, [case for case, _ in cases])
        expected = actual
    return len(cases)


def whatsmyuri_sessions(addresses, client):
    from bulk_write_cases import raw_command
    from session_metadata_cases import uid
    cases = [('admin', {}), ('sample', {}), ('admin', {'help': True}),
             ('admin', {'showPrivileges': True}), ('admin', {'showPrivileges': 'bad'}),
             ('admin', {'unknown': 1}), ('admin', {'apiVersion': '2'}),
             ('admin', {'txnNumber': Int64(1)}), ('admin', {'autocommit': False}),
             ('admin', {'readConcern': {'unknown': 1}}), ('admin', {'writeConcern': {'w': 2}}),
             ('admin', {'maxTimeMS': -1}), ('a.b', {}), ('a b', {})]
    expected = None
    for address in reversed(addresses):
        rows, actual = [], []
        try:
            for index, (database, fields) in enumerate(cases):
                sid = {'id': Binary(bytes([238, index])+bytes(14), 4)}
                assert raw_command(address, 'admin', {'endSessions': [sid]})['ok']
                row = {'case': index}
                rows.append(row)
                reply = exchange(address, BSON.encode({'whatsmyuri': 1, 'lsid': sid,
                                 **fields, '$db': database}), row)
                assert raw_command(address, 'admin', {'refreshLogicalSessionCacheNow': 1})['ok']
                stored = raw_command(address, 'config', {'find': 'system.sessions',
                    'filter': {'_id': {'id': sid['id'], 'uid': uid}}})
                assert stored['ok']
                row['stored'] = stored.raw.hex()
                actual.append([index, reply, bool(stored['cursor']['firstBatch'])])
                assert raw_command(address, 'admin', {'endSessions': [sid]})['ok']
                assert raw_command(address, 'admin', {'refreshLogicalSessionCacheNow': 1})['ok']
        finally:
            observe(rows, expected is None)
        if expected is not None:
            assert actual == expected, [(a, e) for a, e in zip(actual, expected) if a != e]
        expected = actual
    return len(cases)
