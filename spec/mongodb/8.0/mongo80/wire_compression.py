"""Connection-local compression on default and explicitly configured MongoDB 8.0 servers."""

from dataclasses import dataclass, replace
from itertools import combinations, permutations

from . import exhaust
from .model import Model
from .terms import Bind, DifferentFrom, History, Kind, Ref, Step, require


IDS = {"snappy": 1, "zlib": 2, "zstd": 3}
SUITE = "compression-negotiation"
RULES = frozenset(("wire.negotiate", "wire.envelope", "wire.reply_codec", "wire.renegotiate",
                   "wire.stream_codec", "wire.intersection", "wire.tls_codec"))
DEFAULT = "standalone"
ALL = ("snappy", "zstd", "zlib")
CONFIGURED = {"compress-" + ("-".join(codecs) or "disabled"): codecs
              for n in range(len(ALL)) for codecs in combinations(ALL, n)}
SERVERS = {DEFAULT: ALL, **CONFIGURED}
PLAIN = frozenset(name.lower() for name in (
    "hello", "isMaster", "saslStart", "saslContinue", "getnonce", "authenticate",
    "createUser", "updateUser", "copydbSaslStart", "copydbgetnonce", "copydb",
))


def negotiate(requested, enabled=ALL):
    require(all(type(a) is str and a in IDS for a in (*requested, *enabled)), "known codecs")
    require(len(requested) == len(set(requested)), "unique requested codecs")
    return tuple(a for a in requested if a in enabled)


def arguments(profile):
    require(profile in CONFIGURED, "explicit server codec profile")
    return ["--networkMessageCompressors", ",".join(CONFIGURED[profile]) or "disabled"]


def offers():
    for n in range(len(IDS) + 1):
        yield from permutations(IDS, n)


def label(profile, offer):
    server = profile.removeprefix("compress-").replace("-", "_")
    return server + "_offers_" + ("_".join(offer) or "off")


@dataclass(frozen=True)
class Packet(Step):
    negotiated: tuple[str, ...] = ()

    @property
    def compressor(self):
        if self.command.lower() not in PLAIN and self.negotiated:
            return self.negotiated[0]
        return None


@dataclass(frozen=True)
class Reconnect(Packet):
    """Discard the prior socket immediately before this new handshake."""


@dataclass(frozen=True)
class Stream(exhaust.Turn):
    negotiated: tuple[str, ...] = ()

    @property
    def compressor(self):
        return self.negotiated[0]


def packet(step, common, *, reconnect=False):
    extra = []
    if common and step.command.lower() not in PLAIN:
        extra.append("wire.envelope")
    if common and step.expect is not None:
        extra.append("wire.reply_codec")
    kind = Reconnect if reconnect else Packet
    return kind(**vars(replace(step, rules=(*step.rules, *extra))), negotiated=common)


def greeting(offer, common, *, configured=False, identity=None, reconnect=False):
    initial = Model("greeting", "greeting", "admin")
    initial.issue({"hello": 1})
    first = initial.steps[0]
    expected = first.expect
    if common:
        expected = replace(expected, fields={**expected.fields, "compression": list(common)})
    else:
        expected = replace(expected, absent=(*expected.absent, "compression"))
    rules = (*first.rules, "wire.intersection" if configured else "wire.negotiate")
    if identity is not None:
        rules += ("wire.renegotiate",)
        expected = replace(expected, fields={**expected.fields, "connectionId": identity})
    hello = replace(first, request={"hello": 1, "compression": list(offer), "$db": "admin"},
                    expect=expected, rules=rules)
    return packet(hello, common, reconnect=reconnect)


def session(offer, profile=DEFAULT):
    common = negotiate(offer, SERVERS[profile])
    name = "compression_" + ("_".join(offer) or "off")
    if profile != DEFAULT:
        name = "compression_" + label(profile, offer)
    first = greeting(offer, common, configured=profile != DEFAULT)

    model = Model(name, name)
    model.issue({"ping": 1}, flags=1)
    rows = [{"_id": i, "text": "field" * 120 + str(i)} for i in range(3)]
    model.issue({"insert": name, "documents": rows[:2]}, sequence="documents")
    model.issue({"insert": name, "documents": rows[2:], "writeConcern": {"w": 0}},
                sequence="documents", flags=2)
    cursor = model.issue({"find": name, "sort": {"_id": 1}, "batchSize": 1})
    model.issue({"getMore": cursor, "collection": name, "batchSize": 5})
    model.issue({"getMore": cursor, "collection": name})
    return History(name, (first, *(packet(s, common) for s in model.finish().steps)), profile)


def histories():
    yield session(())
    for codec in IDS:
        yield session((codec,))
    for order in permutations(IDS):
        yield session(order)


def reconnect(first, second, *, tls=False):
    require(type(tls) is bool and first != second, "distinct offers on two connections")
    profile = "secure" if tls else DEFAULT
    name = "renegotiate_" + label(profile, first) + "_then_" + ("_".join(second) or "off")
    connection = Ref("firstConnection", Kind.POSITIVE)
    m = Model(name, name)
    result = []
    for i, offer in enumerate((first, second)):
        common = negotiate(offer)
        identity = DifferentFrom(connection) if i else Bind(connection.name, connection.kind)
        result.append(greeting(offer, common, identity=identity, reconnect=bool(i)))
        start = len(m.steps)
        m.issue({"ping": 1}, flags=0 if tls else 1)
        if not tls:
            if i:
                m.issue({"find": name})
            else:
                m.issue({"insert": name, "documents": [{"_id": 1}]}, sequence="documents")
        for s in m.steps[start:]:
            if tls:
                s = replace(s, rules=(*s.rules, "wire.tls_codec"))
            result.append(packet(s, common))
    return History(name, tuple(result), profile)


def streaming(codec):
    """Request a finite exhaust cursor, then reuse the channel after its error."""
    common = negotiate((codec,))
    name = "compression_exhaust_" + codec
    base = exhaust.cursor(DEFAULT, False, label=name)
    steps = [greeting(common, common)]
    for step in base.steps:
        if type(step) is exhaust.Turn:
            rules = (*step.rules, "wire.envelope", "wire.stream_codec")
            steps.append(Stream(**vars(replace(step, rules=rules)), negotiated=common))
        else:
            steps.append(packet(step, common))
    return History(name, tuple(steps))


def extended():
    for profile in SERVERS:
        for offer in offers():
            if profile != DEFAULT or len(offer) == 2:
                yield session(offer, profile)
    for tls in (False, True):
        for old, new in permutations(((), ("snappy",), ("zlib",), ("zstd",)), 2):
            yield reconnect(old, new, tls=tls)
    for name in IDS:
        yield streaming(name)
