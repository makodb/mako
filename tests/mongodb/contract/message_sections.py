"""Decode the sections of an ordinary outgoing C command from the owned fixture."""

import struct

from bsoncodec import Reader
from message_codec import OP_MSG, OP_COMPRESSED, unwrap
from mongo80.terms import Violation
from mongo80.wire_compression import IDS


def sections(message):
    codec = None
    if len(message) >= 25 and struct.unpack_from("<i", message, 12)[0] == OP_COMPRESSED:
        codec = message[24]
        message = unwrap(message, IDS)
    reader = Reader(message)
    length, _, previous, opcode, flags = struct.unpack("<iiiiI", reader.take(20))
    if length != len(message) or previous != 0 or opcode != OP_MSG or flags:
        raise Violation("expected ordinary acknowledged OP_MSG request")
    body = None
    sequences = {}
    while reader.pos < reader.end:
        kind = reader.number("B")
        if kind == 0 and body is None:
            body = reader.document()
        elif kind == 1:
            size = reader.number("i")
            payload = Reader(reader.take(size - 4))
            name = payload.cstring("sequence identifier")
            if name in sequences:
                raise Violation("duplicate sequence identifier")
            documents = []
            while payload.pos < payload.end:
                documents.append(payload.document())
            sequences[name] = documents
        else:
            raise Violation("unexpected OP_MSG section")
    if not body or set(sequences).intersection(body):
        raise Violation("expected one command body without duplicate sequence arguments")
    return {"name": next(iter(body)), "codec": codec, "flags": flags, "body": body, "sequences": sequences}
