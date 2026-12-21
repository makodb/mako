"""Default 8.0 wire compression. Each history owns its connection."""

from dataclasses import dataclass, replace
from itertools import permutations

from .model import Model
from .terms import History, Step, require


IDS = {"snappy": 1, "zlib": 2, "zstd": 3}
PLAIN = frozenset(name.lower() for name in (
    "hello", "isMaster", "saslStart", "saslContinue", "getnonce", "authenticate",
    "createUser", "updateUser", "copydbSaslStart", "copydbgetnonce", "copydb",
))


def negotiate(requested, enabled=tuple(IDS)):
    require(all(type(a) is str and a in IDS for a in (*requested, *enabled)), "known codecs")
    require(len(requested) == len(set(requested)), "unique requested codecs")
    return tuple(a for a in requested if a in enabled)


@dataclass(frozen=True)
class Packet(Step):
    negotiated: tuple[str, ...] = ()

    @property
    def compressor(self):
        if self.command.lower() not in PLAIN and self.negotiated:
            return self.negotiated[0]
        return None


def session(offer):
    common = negotiate(offer)
    name = "compression_" + ("_".join(offer) or "off")
    initial = Model(name, name, "admin")
    initial.issue({"hello": 1})
    first = initial.steps[0]
    expected = first.expect
    if common:
        expected = replace(expected, fields={**expected.fields, "compression": list(common)})
    else:
        expected = replace(expected, absent=(*expected.absent, "compression"))
    greeting = replace(first, request={"hello": 1, "compression": list(offer), "$db": "admin"},
                       expect=expected, rules=(*first.rules, "wire.negotiate"))

    model = Model(name, name)
    model.issue({"ping": 1}, flags=1)
    rows = [{"_id": i, "text": "field" * 120 + str(i)} for i in range(3)]
    model.issue({"insert": name, "documents": rows[:2]}, sequence="documents")
    model.issue({"insert": name, "documents": rows[2:], "writeConcern": {"w": 0}},
                sequence="documents", flags=2)
    cursor = model.issue({"find": name, "sort": {"_id": 1}, "batchSize": 1})
    model.issue({"getMore": cursor, "collection": name, "batchSize": 5})
    model.issue({"getMore": cursor, "collection": name})
    packets = []
    for step in (greeting, *model.finish().steps):
        extra = []
        if common and step.command.lower() not in PLAIN:
            extra.append("wire.envelope")
        if common and step.expect is not None:
            extra.append("wire.reply_codec")
        packet = Packet(**vars(replace(step, rules=(*step.rules, *extra))), negotiated=common)
        packets.append(packet)
    return History(name, tuple(packets))


def histories():
    yield session(())
    for codec in IDS:
        yield session((codec,))
    for order in permutations(IDS):
        yield session(order)
