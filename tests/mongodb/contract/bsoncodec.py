"""Small strict BSON transport codec for the contract's typed value domain.

Grammar: https://bsonspec.org/spec.html. Extra reply metadata may contain
timestamps and non-generic binary values. No coercion through JSON.
"""

import secrets
import struct
from functools import cache

from mongo80.terms import CorpusDocument

from mongo80.terms import (Binary, BsonLimit, BulkOversize, Code, DBPointer, Decimal128, FreshPassword, Long, Millis,
                           MapFields, ObjectId, Regex, RepeatedText, Symbol, Timestamp, Undefined, Unsupported, Violation)


def i32(n):
    return struct.pack("<i", n)


def cstring(s):
    if type(s) is not str or "\x00" in s:
        raise ValueError("invalid BSON key")
    return s.encode() + b"\x00"


@cache
def storage_samples():
    import sources
    return frozenset(bytes.fromhex(r["canonical_bson"]) for r in sources.rows("bson_corpus") if r["group"] == "valid")


def element(value):
    if type(value) is CorpusDocument:
        if value.data not in storage_samples():
            raise ValueError("unregistered BSON corpus document")
        return 3, value.data
    if type(value) is BsonLimit:
        return value.value, b""
    if value is None:
        return 10, b""
    if type(value) is bool:
        return 8, bytes([value])
    if type(value) is int:
        return 16, i32(value)
    if type(value) is Long:
        return 18, struct.pack("<q", value)
    if type(value) is float:
        return 1, struct.pack("<d", value)
    if type(value) is BulkOversize:
        prefix, char = (b"contract.", b"c") if value.field == "namespace" else (b"", b"b")
        return 2, i32(len(prefix) + value.size + 1) + prefix + char * value.size + b"\x00"
    if type(value) is RepeatedText:
        return 2, i32(value.size + 1) + value.char.encode() * value.size + b"\x00"
    if type(value) is str:
        data = value.encode() + b"\x00"
        return 2, i32(len(data)) + data
    if type(value) is dict:
        return 3, encode(value)
    if type(value) is list:
        return 4, encode({str(i): entry for i, entry in enumerate(value)})
    if type(value) is Binary:
        inner = i32(len(value.data)) if value.subtype == 2 else b""
        return 5, i32(len(inner) + len(value.data)) + bytes([value.subtype]) + inner + value.data
    if type(value) is Undefined:
        return 6, b""
    if type(value) is ObjectId and len(value.data) == 12:
        return 7, value.data
    if type(value) is Millis:
        return 9, struct.pack("<q", value.value)
    if type(value) is Regex:
        return 11, cstring(value.pattern) + cstring(value.options)
    if type(value) is DBPointer:
        return 12, element(value.namespace)[1] + value.identifier.data
    if type(value) is Symbol:
        return 14, element(value.text)[1]
    if type(value) is Code:
        payload = element(value.text)[1]
        if value.scope is None:
            return 13, payload
        payload += encode(value.scope)
        return 15, i32(4 + len(payload)) + payload
    if type(value) is Timestamp:
        return 17, struct.pack("<Q", value.value)
    if type(value) is Decimal128:
        return 19, value.bits.to_bytes(16, "little")
    raise ValueError(f"unsupported BSON value {value!r}")


def prepare_request(doc, *, generate=secrets.token_urlsafe):
    """Replace a setup marker only at the adapter boundary, never in the plan."""
    if "api" in doc and "command" in doc and type(doc["command"]) is dict:
        return {**doc, "command": prepare_request(doc["command"], generate=generate)}
    if type(doc.get("pwd")) is not FreshPassword:
        return doc
    if next(iter(doc)) not in ("createUser", "updateUser"):
        raise ValueError("password input outside account setup")
    return {**doc, "pwd": generate(32)}


def encode(doc):
    body = bytearray()
    for key, value in doc.items():
        tag, payload = element(value)
        body.append(tag)
        body.extend(cstring(key))
        body.extend(payload)
    return i32(len(body) + 5) + body + b"\x00"


class Reader:
    def __init__(self, data, *, corpus=False):
        self.corpus = corpus
        self.data = data
        self.pos = 0
        self.end = len(data)

    def take(self, size):
        if size < 0 or self.pos + size > self.end:
            raise Violation("invalid BSON length")
        self.pos += size
        return self.data[self.pos-size:self.pos]

    def number(self, fmt):
        return struct.unpack("<" + fmt, self.take(struct.calcsize("<" + fmt)))[0]

    def cstring(self, name):
        stop = self.data.find(b"\x00", self.pos, self.end - 1)
        if stop < 0:
            raise Violation("unterminated BSON " + name)
        return self.take(stop - self.pos + 1)[:-1].decode()

    def value(self, tag, depth):
        if tag in (0xff, 0x7f):
            return BsonLimit(tag)
        if tag == 1:
            return self.number("d")
        if tag == 2:
            data = self.take(self.number("i"))
            if not data.endswith(b"\x00"):
                raise Violation("unterminated BSON string")
            return data[:-1].decode()
        if tag in (3, 4):
            doc = self.document(depth + 1)
            if tag == 3:
                return doc
            if any(k != str(i) for i, k in enumerate(doc)):
                raise Violation("noncanonical BSON array keys")
            return list(doc.values())
        if tag == 5:
            size, subtype = self.number("i"), self.number("B")
            if subtype == 2 and self.number("i") != size - 4:
                raise Violation("invalid old binary length")
            return Binary(self.take(size - 4 if subtype == 2 else size), subtype)
        if tag == 6:
            return Undefined()
        if tag == 7:
            return ObjectId(self.take(12))
        if tag == 8:
            value = self.number("B")
            if value > 1:
                raise Violation("invalid BSON boolean")
            return bool(value)
        if tag == 9:
            return Millis(self.number("q"))
        if tag == 10:
            return None
        if tag == 11:
            try:
                return Regex(self.cstring("regex pattern"), self.cstring("regex options"))
            except Unsupported as error:
                raise Violation(str(error)) from error
        if tag == 12:
            namespace = self.value(2, depth)
            if "\0" in namespace:
                raise Violation("embedded NUL in DBPointer namespace")
            return DBPointer(namespace, self.value(7, depth))
        if tag == 14:
            return Symbol(self.value(2, depth))
        if tag in (13, 15):
            start = self.pos
            length = self.number("i") if tag == 15 else None
            text = self.value(2, depth)
            scope = self.document(depth + 1) if tag == 15 else None
            if length is not None and self.pos != start + length:
                raise Violation("bad BSON code with scope boundary")
            if "\0" in text:
                raise Violation("embedded NUL in JavaScript code")
            return Code(text, scope)
        if tag == 16:
            return self.number("i")
        if tag == 17:
            return Timestamp(self.number("Q"))
        if tag == 18:
            return Long(self.number("q"))
        if tag == 19:
            return Decimal128(int.from_bytes(self.take(16), "little"))
        raise ValueError(f"unmodeled BSON tag {tag}")

    def document(self, depth=0, *, shard_map=False, driver_map=False, pairs=False):
        if depth > 200:
            raise ValueError("document exceeds the adapter depth limit")
        outer = self.end
        size = self.number("i")
        self.end = self.pos + size - 4
        if size < 5 or self.end > outer or self.data[self.end - 1] != 0:
            raise Violation("bad BSON document boundary")
        doc = {}
        entries = [] if pairs else None
        while self.pos < self.end - 1:
            tag = self.number("B")
            key = self.cstring("key")
            if pairs:
                if tag != 2:
                    raise Violation("getShardMap requires string mapping values")
                entries.append((key, self.value(tag, depth)))
                continue
            if key in doc:
                raise Violation(f"duplicate BSON key {key!r}")
            # Preserve every mapping entry on the three named paths only.
            # All framing, wrapper and nested metadata remain strict BSON.
            if tag == 3 and self.corpus and key == "specimen":
                # Keep NaN payloads, signed zero and embedded NULs in code as stored bytes.
                size = self.number("i")
                if size < 5 or self.pos + size - 4 >= self.end:
                    raise Violation("invalid corpus document length")
                raw = i32(size) + self.take(size - 4)
                if raw[-1]:
                    raise Violation("invalid corpus document terminator")
                doc[key] = CorpusDocument(raw)
            elif tag == 3 and driver_map and key == "reply":
                doc[key] = self.document(depth + 1, shard_map=True)
            elif tag == 3 and shard_map and key in ("map", "hosts", "connStrings"):
                doc[key] = self.document(depth + 1, pairs=True)
            else:
                doc[key] = self.value(tag, depth)
        if self.pos != self.end - 1:
            raise Violation("payload consumed BSON terminator")
        self.pos += 1
        self.end = outer
        return MapFields(tuple(entries)) if pairs else doc


def decode(data, *, shard_map=False, corpus=False):
    reader = Reader(data, corpus=corpus)
    doc = reader.document(shard_map=shard_map)
    if reader.pos != reader.end:
        raise Violation("trailing BSON bytes")
    return doc
