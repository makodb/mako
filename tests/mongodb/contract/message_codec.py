"""Bounded OP_COMPRESSED adapter using the build image's standard codecs."""

import ctypes as c
from functools import cache
import struct
import zlib

from mongo80.terms import Violation
from mongo80.wire_compression import IDS


OP_MSG = 2013
OP_COMPRESSED = 2012
MAX_FRAME = 48_000_000
ENVELOPE = struct.Struct("<iiiiiiB")


@cache
def snappy():
    lib = c.CDLL("libsnappy.so.1")
    lib.snappy_max_compressed_length.argtypes = [c.c_size_t]
    lib.snappy_max_compressed_length.restype = c.c_size_t
    for function in (lib.snappy_compress, lib.snappy_uncompress):
        function.argtypes = [c.c_char_p, c.c_size_t, c.c_void_p, c.POINTER(c.c_size_t)]
        function.restype = c.c_int
    return lib


@cache
def zstd():
    lib = c.CDLL("libzstd.so.1")
    lib.ZSTD_compressBound.argtypes = [c.c_size_t]
    lib.ZSTD_compressBound.restype = c.c_size_t
    buffers = [c.c_void_p, c.c_size_t, c.c_char_p, c.c_size_t]
    lib.ZSTD_compress.argtypes = [*buffers, c.c_int]
    lib.ZSTD_compress.restype = c.c_size_t
    lib.ZSTD_decompress.argtypes = buffers
    lib.ZSTD_decompress.restype = c.c_size_t
    lib.ZSTD_isError.argtypes = [c.c_size_t]
    lib.ZSTD_isError.restype = c.c_uint
    return lib


def transform(name, payload, expected=None):
    """Read at most a frame. Decompress into a buffer of the declared size."""
    encode = expected is None
    if type(payload) is not bytes or not 0 < len(payload) <= MAX_FRAME:
        raise Violation("wire.envelope invalid payload size")
    if not encode and (type(expected) is not int or not 10 <= expected <= MAX_FRAME - 16):
        raise Violation("wire.envelope invalid uncompressed size")
    if name == "zlib":
        if encode:
            return zlib.compress(payload)
        stream = zlib.decompressobj()
        try:
            result = stream.decompress(payload, expected + 1)
        except zlib.error as exc:
            raise Violation("wire.envelope invalid zlib stream") from exc
        if not stream.eof or stream.unused_data or stream.unconsumed_tail:
            raise Violation("wire.envelope incomplete or excess zlib data")
    elif name == "snappy":
        lib = snappy()
        size = c.c_size_t(lib.snappy_max_compressed_length(len(payload)) if encode else expected)
        out = c.create_string_buffer(size.value)
        function = lib.snappy_compress if encode else lib.snappy_uncompress
        if function(payload, len(payload), out, c.byref(size)) or size.value > len(out):
            raise Violation("wire.envelope invalid snappy block")
        result = out[:size.value]
    elif name == "zstd":
        lib = zstd()
        out = c.create_string_buffer(lib.ZSTD_compressBound(len(payload)) if encode else expected)
        args = out, len(out), payload, len(payload)
        size = lib.ZSTD_compress(*args, 3) if encode else lib.ZSTD_decompress(*args)
        if lib.ZSTD_isError(size) or size > len(out):
            raise Violation("wire.envelope invalid zstd frame")
        result = out[:size]
    else:
        raise Violation("wire.envelope unknown codec")
    if not encode and len(result) != expected:
        raise Violation("wire.envelope incorrect uncompressed length")
    return result


def wrap(msg, codec):
    if not 26 <= len(msg) <= MAX_FRAME:
        raise Violation("wire.envelope invalid inner length")
    length, sender, original, opcode = struct.unpack_from("<iiii", msg)
    if opcode != OP_MSG or length != len(msg):
        raise Violation("wire.envelope invalid inner message")
    block = transform(codec, msg[16:])
    length = ENVELOPE.size + len(block)
    if length > MAX_FRAME:
        raise Violation("wire.envelope oversized message")
    return ENVELOPE.pack(length, sender, original, OP_COMPRESSED, opcode, len(msg) - 16, IDS[codec]) + block


def unwrap(msg, negotiated):
    if not ENVELOPE.size < len(msg) <= MAX_FRAME:
        raise Violation("wire.envelope invalid length")
    length, sender, original, opcode, inner, expected, identifier = ENVELOPE.unpack_from(msg)
    if length != len(msg) or opcode != OP_COMPRESSED or inner != OP_MSG:
        raise Violation("wire.envelope invalid header")
    codec = next((name for name in negotiated if IDS[name] == identifier), None)
    if codec is None:
        raise Violation("wire.reply_codec unnegotiated compressor")
    payload = transform(codec, msg[ENVELOPE.size:], expected)
    return struct.pack("<iiii", 16 + expected, sender, original, inner) + payload
