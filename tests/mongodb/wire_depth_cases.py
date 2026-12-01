"""BSON wire/storage nesting boundaries and connection reuse after overflow."""
from hashlib import sha256
import socket
import struct

from bson import BSON, Code

from cursor_resource_cases import wire_database
from insert_growth_cases import sequence_database
from update_cases import outcome


def nested(kind, depth, leaf):
    value = leaf
    for _ in range(depth):
        value = {'x': value} if kind == 'object' else ([value] if kind == 'array' else Code('x', {'x': value}))
    return value


def wire_depth_cases(addresses, client):
    expected = None
    for address in reversed(addresses):
        actual = []
        with client(address) as connection:
            database = connection.wire_depth
            for transport, factory in [('body', wire_database), ('sequence', sequence_database)]:
                with factory(address, 'wire_depth') as wire:
                    for kind in ['object', 'array', 'scope']:
                        depths = [125, 127, 128, 178, 179, 180, 198, 199, 200, 201, 205] if kind != 'scope' else [88, 89, 90, 98, 99, 100, 101, 125]
                        for depth in depths:
                            for leaf in [1, {}, []]:
                                database.rows.drop()
                                row = {'_id': 1, 'a': nested(kind, depth, leaf)}
                                reply = outcome(wire, {'insert': 'rows', 'documents': [row]})
                                assert wire.command({'ping': 1})['ok'] == 1
                                rows = list(database.rows.find({}))
                                if isinstance(reply, dict) and reply['n']:
                                    assert len(rows) == 1 and BSON.encode(rows[0]) == BSON.encode(row)
                                else:
                                    assert rows == [], (transport, kind, depth, leaf, reply)
                                result = (reply, [sha256(BSON.encode(value)).hexdigest() for value in rows])
                                if expected is not None:
                                    assert result == expected[len(actual)], (transport, kind, depth, leaf, result, expected[len(actual)])
                                actual.append(result)
                    for kind in ['object', 'array', 'scope']:
                        depths = [179, 180, 198, 199, 200, 201] if kind != 'scope' else [98, 99, 100, 101]
                        for depth in depths:
                            for ordered in [False, True]:
                                database.rows.drop()
                                reply = outcome(wire, {'insert': 'rows', 'ordered': ordered, 'documents': [
                                    {'_id': 0}, {'_id': 1, 'a': nested(kind, depth, {})}, {'_id': 2}]})
                                assert wire.command({'ping': 1})['ok'] == 1
                                ids = sorted(row['_id'] for row in database.rows.find({}, {'_id': 1}))
                                result = (reply, ids)
                                if expected is not None:
                                    assert result == expected[len(actual)], (transport, kind, depth, ordered, result, expected[len(actual)])
                                actual.append(result)
            expected = actual
    return len(expected)


def wire_depth_envelopes(addresses, client):
    expected = None
    for address in reversed(addresses):
        actual = []
        host, port = address.rsplit(':', 1)
        for mode in ['body', 'legacy', 'unacknowledged']:
            for kind in ['object', 'array', 'scope']:
                for depth in ([199, 200, 201, 205] if kind != 'scope' else [99, 100, 101]):
                    for leaf in [1, {}, []]:
                        value = nested(kind, depth, leaf)
                        command = {'hello': 1, 'comment': value} if mode == 'legacy' else {'ping': 1, 'comment': value, '$db': 'admin'}
                        if mode == 'unacknowledged':
                            command = {'insert': 'rows', 'documents': [{'_id': 1, 'a': value}], 'writeConcern': {'w': 0}, '$db': 'wire_depth_unack'}
                        encoded = BSON.encode(command)
                        if mode == 'legacy':
                            payload = b'\0' * 4 + b'admin.$cmd\0' + struct.pack('<ii', 0, -1) + encoded
                            opcode = 2004
                        else:
                            payload = struct.pack('<i', 2 if mode == 'unacknowledged' else 0) + b'\0' + encoded
                            opcode = 2013
                        frame = struct.pack('<iiii', len(payload) + 16, 7, 0, opcode) + payload
                        ping = b'\0' * 5 + BSON.encode({'ping': 1, '$db': 'admin'})
                        follow = struct.pack('<iiii', len(ping) + 16, 8, 0, 2013) + ping
                        with socket.create_connection((host, int(port)), timeout=30) as connection, connection.makefile('rb') as reader:
                            connection.sendall(frame + follow)
                            result = []
                            for _ in range(1 if mode == 'unacknowledged' else 2):
                                header = reader.read(16)
                                assert len(header) == 16, (mode, kind, depth, 'connection closed')
                                length, _, response, op = struct.unpack('<iiii', header)
                                assert 21 <= length <= 48_000_000
                                payload = reader.read(length - 16)
                                assert len(payload) == length - 16
                                body = BSON(payload[20 if op == 1 else 5:]).decode()
                                result.append((response, op, body['ok'], body.get('code'), body.get('codeName')))
                            assert result[-1] == (8, 2013, 1.0, None, None), result
                        if expected is not None:
                            assert result == expected[len(actual)], (mode, kind, depth, leaf, result, expected[len(actual)])
                        actual.append(result)
        expected = actual
    return len(expected)
