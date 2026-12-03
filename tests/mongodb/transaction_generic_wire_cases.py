"""Persistent sockets, checksums, moreToCome and transaction document sequences."""
import socket
import struct
from itertools import product
from bson import BSON
from transaction_generic_cases import rawdoc


def crc32c(data):
    crc = 0xffffffff
    for byte in data:
        crc ^= byte
        for _ in range(8):
            crc = (crc >> 1) ^ (0x82f63b78 if crc & 1 else 0)
    return crc ^ 0xffffffff


def frame(command, flags=0, sequence=None, before=False, request_id=1):
    body = b'\0'+command
    if sequence is not None:
        key, documents = sequence
        data = key.encode()+b'\0'+b''.join(BSON.encode(document) for document in documents)
        section = b'\1'+struct.pack('<i', len(data)+4)+data
        body = section+body if before else body+section
    body = struct.pack('<I', flags)+body
    header = struct.pack('<iiii', len(body)+16+(4 if flags & 1 else 0), request_id, 0, 2013)
    data = header+body
    return data+struct.pack('<I', crc32c(data)) if flags & 1 else data


def requests():
    for name in ['commitTransaction', 'abortTransaction']:
        cases = [
            [('help', False), ('help', False)],
            [('help', False), ('help', 'bad')],
            [('recoveryToken', rawdoc([('recoveryShardId', 's'), ('recoveryShardId', 's')]))],
            [('comment', rawdoc([('x', 1), ('x', False)]))],
            [(name, 1)],
        ]
        for index, fields in enumerate(cases):
            for flags in [0, 1, 2, 3]:
                command = rawdoc([(name, 1)]+fields+[('$db', 'admin')]).raw
                yield [name, 'persistent', index, flags], frame(command, flags)
        for field, documents, before in product(['recoveryToken', 'unknown', 'comment', 'lsid'], [[], [{'x': 1}]], [False, True]):
            command = BSON.encode({name: 1, '$db': 'admin'})
            yield [name, 'sequence', field, len(documents), before], frame(command, sequence=(field, documents), before=before)


def exchange(address, encoded):
    host, port = address.rsplit(':', 1)
    ping = frame(BSON.encode({'ping': 1, '$db': 'admin'}), request_id=10)
    replies = []
    with socket.create_connection((host, int(port)), timeout=10) as wire, wire.makefile('rb') as reader:
        wire.sendall(encoded+ping)
        while True:
            header = reader.read(16)
            if not header:
                return {'closed': True, 'replies': replies}
            assert len(header) == 16, header.hex()
            size, _, response, opcode = struct.unpack('<iiii', header)
            assert opcode == 2013 and 21 <= size <= 48_000_000
            body = reader.read(size-16)
            assert len(body) == size-16 and body[4] == 0
            flags = struct.unpack('<I', body[:4])[0]
            assert flags in [0, 1], flags
            if flags & 1:
                assert crc32c(header+body[:-4]) == struct.unpack('<I', body[-4:])[0]
                body = body[:-4]
            replies.append({'response_to': response, 'flags': flags, 'reply': body[5:].hex()})
            if response == 10:
                return {'closed': False, 'replies': replies}
            assert response == 1 and len(replies) == 1, replies


def observe(rows, reference): pass


def transaction_generic_wire(addresses, client):
    cases = list(requests()); expected = None
    for address in reversed(addresses):
        rows = [{'case': label, 'frame': encoded.hex(), 'result': exchange(address, encoded)} for label, encoded in cases]
        observe(rows, expected is None)
        actual = [row['result'] for row in rows]
        if expected is not None:
            differences = [(cases[i][0], actual[i], expected[i]) for i in range(len(cases)) if actual[i] != expected[i]]
            assert not differences, differences[:20]
        expected = actual
    return len(cases)
