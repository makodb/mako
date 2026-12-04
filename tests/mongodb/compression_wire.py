"""Wire compression probes using the installed compression libraries."""
import ctypes
import socket
import struct
import zlib
from bson import BSON
from transaction_generic_wire_cases import frame, crc32c

MAX_MESSAGE = 48_000_000


def library(name, entries):
    value = ctypes.CDLL(name)
    for symbol, result, args in entries:
        function = getattr(value, symbol)
        function.restype = result
        function.argtypes = args
    return value


P = ctypes.c_void_p
N = ctypes.c_size_t
snappy = library('libsnappy.so.1', [
    ('snappy_max_compressed_length', N, [N]),
    ('snappy_compress', ctypes.c_int, [P, N, P, ctypes.POINTER(N)]),
    ('snappy_uncompress', ctypes.c_int, [P, N, P, ctypes.POINTER(N)]),
])
zstd = library('libzstd.so.1', [
    ('ZSTD_compressBound', N, [N]),
    ('ZSTD_compress', N, [P, N, P, N, ctypes.c_int]),
    ('ZSTD_decompress', N, [P, N, P, N]),
    ('ZSTD_isError', ctypes.c_uint, [N]),
])


def compress(data, algorithm):
    if algorithm == 0:
        return data
    if algorithm == 2:
        return zlib.compress(data)
    if algorithm == 1:
        size = N(snappy.snappy_max_compressed_length(len(data)))
        output = ctypes.create_string_buffer(size.value)
        assert snappy.snappy_compress(data, len(data), output, ctypes.byref(size)) == 0
        return output.raw[:size.value]
    assert algorithm == 3
    size = zstd.ZSTD_compressBound(len(data))
    output = ctypes.create_string_buffer(size)
    written = zstd.ZSTD_compress(output, size, data, len(data), 6)
    assert not zstd.ZSTD_isError(written)
    return output.raw[:written]


def decompress(data, algorithm, size):
    assert 0 <= size <= MAX_MESSAGE - 16, size
    if algorithm == 0:
        result = data
    elif algorithm == 2:
        decoder = zlib.decompressobj()
        result = decoder.decompress(data, size + 1)
        assert decoder.eof and not decoder.unconsumed_tail
    else:
        output = ctypes.create_string_buffer(max(1, size))
        if algorithm == 1:
            written = N(size)
            assert snappy.snappy_uncompress(data, len(data), output, ctypes.byref(written)) == 0
            written = written.value
        else:
            assert algorithm == 3
            written = zstd.ZSTD_decompress(output, size, data, len(data))
            assert not zstd.ZSTD_isError(written)
        result = output.raw[:written]
    assert len(result) == size, (len(result), size)
    return result


def compressed(message, algorithm, size=None, opcode=None, payload=None):
    _, request_id, response_to, original = struct.unpack('<iiii', message[:16])
    payload = compress(message[16:], algorithm) if payload is None else payload
    body = struct.pack('<iiB', original if opcode is None else opcode,
                       len(message)-16 if size is None else size, algorithm) + payload
    return struct.pack('<iiii', len(body)+16, request_id, response_to, 2012) + body


def receive(reader):
    header = reader.read(16)
    if not header:
        return None
    assert len(header) == 16, header.hex()
    size, request_id, response_to, opcode = struct.unpack('<iiii', header)
    assert 16 <= size <= MAX_MESSAGE, size
    body = reader.read(size-16)
    assert len(body) == size-16
    original = header+body
    algorithm = None
    if opcode == 2012:
        assert len(body) >= 9
        opcode, expected, algorithm = struct.unpack('<iiB', body[:9])
        body = decompress(body[9:], algorithm, expected)
        header = struct.pack('<iiii', len(body)+16, request_id, response_to, opcode)
    if opcode == 2013:
        flags = struct.unpack('<I', body[:4])[0]
        assert body[4] == 0
        if flags & 1:
            assert crc32c(header+body[:-4]) == struct.unpack('<I', body[-4:])[0]
            body = body[:-4]
        document = body[5:]
    else:
        assert opcode == 1
        flags = struct.unpack('<i', body[:4])[0]
        assert struct.unpack('<i', body[16:20])[0] == 1
        document = body[20:]
    return {'frame': original.hex(), 'compressor': algorithm, 'opcode': opcode,
            'response_to': response_to, 'flags': flags, 'reply': document.hex()}


def connection(address):
    host, port = address.rsplit(':', 1)
    return socket.create_connection((host, int(port)), timeout=10)


def document(command, request_id=1, flags=0):
    return frame(BSON.encode(command), request_id=request_id, flags=flags)
