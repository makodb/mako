"""Inspect the 2.6.1 loop index on a separate, precompiled loopback GridFS script."""

from socketserver import TCPServer

import bsoncodec
from mongo80 import grid_removal
from mongo80.terms import Violation, same_pattern


def registered(plan, replies=None):
    original, script = grid_removal.DIAGNOSTIC.compile()
    if not same_pattern(plan, original) or replies is not None and not same_pattern(replies, script):
        raise ValueError("unregistered revision index observation")


def private(peer, port, plan):
    if (type(peer) is not TCPServer or not getattr(peer, "inspect_indices", False)
            or peer.socket.getsockname() != ("127.0.0.1", port)):
        raise ValueError("expected the dedicated local removal peer")
    registered(plan)


class RevisionReader(bsoncodec.Reader):
    """Keep exactly three repeated indices and ObjectIds as evidence of an invalid array.

    Never turn these into an array, accept them in an ordinary command or
    change the BSON codec. The enclosing event or sequence still has to
    match the complete predicate, including each ID at its exact position.
    """

    def __init__(self, data):
        super().__init__(data)
        self.repeated = 0

    def value(self, tag, depth):
        if tag == 4 and self.pos >= 5 and self.data[self.pos - 5:self.pos] == b"\x04$in\0":
            # Four-byte length, three tag/key/ObjectId elements and the terminator.
            length = 4 + 3 * (1 + 2 + 12) + 1
            raw = self.data[self.pos:min(self.end, self.pos + length)]
            if (len(raw) == length and raw[:4] == bsoncodec.i32(length) and raw[-1] == 0
                    and all(raw[i:i + 3] == b"\x070\0" for i in (4, 19, 34))):
                sub = bsoncodec.Reader(self.take(length))
                sub.take(4)
                pairs = []
                for _ in range(3):
                    kind = sub.number("B")
                    key = sub.cstring("index")
                    pairs.append((key, sub.value(kind, depth + 1)))
                self.repeated += 1
                return grid_removal.RepeatedIndices(tuple(pairs))
        return super().value(tag, depth)

    def verify(self, count):
        if self.pos != self.end or self.repeated != count:
            raise Violation("incorrect number of repeated-index projections")


def results(plan, data):
    """Check both delete observations inside this one synchronous wrapper call."""
    registered(plan)
    reader = RevisionReader(data)
    output = []
    for expected in (0, 2, 0):
        before = reader.repeated
        output.append(reader.document())
        if reader.repeated - before != expected:
            raise Violation("unexpected revision index count in callback")
    reader.verify(2)
    return output
