"""First OP_MSG greeting metadata and connection-scoped invariants."""

from dataclasses import dataclass, replace

from . import replica
from .terms import Step
from .placement import cursor
from .routing import admin
from .statistics import encoded_size
from .terms import Bind, Contains, History, IfPresent, Kind, NamespaceIn, Number, Ref, SameInteger
from .terms import SourceReview, fail, ok, require

SUITE = "hello-fields"
BASE = {"driver": {"name": "wire-spec", "version": "1"}, "os": {"type": "unknown"}}
IDENTITY = Ref("connection", Kind.POSITIVE)
SHELL = {"forShell": True, "hostInfo": "localhost", "hangUpOnStepDown": False}
RANGE = {"minWireVersion": 0, "maxWireVersion": 25}


def metadata(size):
    doc = {**BASE, "platform": "testing"}
    needed = size - encoded_size(doc)
    require(needed >= 0, "metadata size")
    return {**doc, "platform": doc["platform"] + "x" * needed}


def hello(rule, request, error=None, *, again=False):
    identity = SameInteger(IDENTITY) if again else Bind(IDENTITY.name, IDENTITY.kind)
    reply = fail(error) if error else ok(isWritablePrimary=True, maxWireVersion=Number(25, True),
                                         connectionId=identity, helloOk=IfPresent(True))
    return admin("greeting." + rule, {"hello": 1, **request}, reply)


def first(name, document, error=None, profile="standalone", *, rule="metadata"):
    return History("greeting_" + name, (hello(rule, {"client": document}, error),), profile)


def inspect(doc):
    conditions = {"connectionId": IDENTITY}
    stages = [{"$currentOp": {"allUsers": True, "idleConnections": False}}, {"$match": conditions}]
    entry = Contains({"connectionId": SameInteger(IDENTITY), "appName": doc["application"]["name"],
                      "clientMetadata": Contains(doc)})
    return admin("greeting.current", {"aggregate": 1, "pipeline": stages, "cursor": {}},
                 cursor([entry], NamespaceIn("admin")))


def connection():
    doc = {**BASE, "application": {"name": "contract-初"}}
    changed = {**BASE, "application": {"name": "replacement"}}
    steps = (hello("metadata", {"client": doc, "helloOk": True}), inspect(doc),
             hello("metadata", {}, again=True), hello("once", {"client": changed}, 186),
             hello("metadata", {}, again=True), inspect(doc))
    return History("greeting_once", steps)


def typed_repeats():
    doc = {**BASE, "application": {"name": "contract-typed"}}
    original = hello("metadata", {"client": doc})
    follow = hello("metadata", {}, again=True)
    # The C driver monitoring example sends a marker on an already
    # initialized connection. It supplies no credentials or payload.
    marker = {"speculativeAuthenticate": {"saslStart": 1}}
    malformed = hello("repeat_type", {"client": "application"}, 14)
    locked = SourceReview("greeting.repeat_once", fail(186))
    return History("greeting_typed_repeats", (
        original, inspect(doc),
        replace(malformed, review=locked), follow, inspect(doc),
        hello("marker", marker, again=True),
        hello("repeat_type", {"speculativeAuthenticate": 1}, 14), follow, inspect(doc)))


def descriptor():
    def change(value, result):
        return admin("greeting.service", {"setParameter": 1, "automationServiceDescriptor": value}, result)

    def read(value=None):
        result = (ok(automationServiceDescriptor=value) if value else
                  Contains(ok().fields, (*ok().absent, "automationServiceDescriptor")))
        return admin("greeting.service", {"hello": 1}, result)

    label = "discovery"
    maximum = "s" * 64
    return History("greeting_service", (read(), change(label, ok()), read(label),
                                       change(1, fail(14)), read(label),
                                       change(maximum + "s", fail(15)), read(label),
                                       change(maximum, ok(was=label)), read(maximum),
                                       change("", ok(was=maximum)), read()))


@dataclass(frozen=True)
class LegacyGreeting(Step):
    @property
    def command(self):
        return "hello"


def negotiation(profile, spelling):
    require(profile in ("standalone", replica.ROUTER) and spelling in ("isMaster", "ismaster"),
            "unversioned legacy greeting")
    topics = ("wire.frame", "wire.body", "greeting.negotiate")
    extra = {"msg": "isdbgrid"} if profile == replica.ROUTER else {"readOnly": False}
    steps = []
    for i, offer in enumerate(({}, {"helloOk": True})):
        identity = SameInteger(IDENTITY) if i else Bind(IDENTITY.name, IDENTITY.kind)
        result = ok(ismaster=True, maxWireVersion=Number(25, True), connectionId=identity, **offer, **extra)
        absent = ("isWritablePrimary",) if offer else ("helloOk", "isWritablePrimary")
        steps.append(LegacyGreeting(topics, {spelling: 1, **offer, "$db": "admin"},
                                    replace(result, absent=(*result.absent, *absent))))
    status = ok(isWritablePrimary=True, maxWireVersion=Number(25, True), connectionId=SameInteger(IDENTITY), **extra)
    steps.append(Step(topics, {"hello": 1, "$db": "admin"}, replace(status, absent=(*status.absent, "ismaster"))))
    return History("greeting_negotiate_" + profile + ("_mixed" if spelling == "isMaster" else "_lower"),
                   tuple(steps), profile)


def negotiations():
    return tuple(negotiation(profile, spelling) for profile in ("standalone", replica.ROUTER)
                 for spelling in ("isMaster", "ismaster"))


def histories():
    yield from negotiations()
    yield connection()
    yield typed_repeats()
    yield descriptor()
    yield first("minimal", BASE)
    yield first("extension", {**BASE, "custom": {"nested": 1}})
    for name, value in (("ascii", "a" * 128), ("utf8", "月" * 42 + "é")):
        for extra in (False, True):
            label = name + ("_over" if extra else "_at")
            app = {"application": {"name": value + ("z" if extra else "")}}
            yield first(label, {**BASE, **app}, 184 if extra else None, rule="app")
    for profile in ("standalone", replica.ROUTER):
        for size in (511, 512, 513):
            yield first(profile + "_" + str(size), metadata(size), 185 if size > 512 else None,
                        profile, rule="size")
    for key, field in (("driver", "name"), ("driver", "version"), ("os", "type")):
        label = key + "_" + field
        rest = {k: v for k, v in BASE[key].items() if k != field}
        yield first(label + "_missing", {**BASE, key: rest}, 183)
        yield first(label + "_type", {**BASE, key: {**rest, field: 1}}, 14)
    for key in ("driver", "os"):
        yield first("no_" + key, {k: v for k, v in BASE.items() if k != key}, 183)
    yield first("app_type", {**BASE, "application": {"name": 1}}, 14)
    for name, doc in (("shell", SHELL), ("future", {"futureField": {"v": 1}}),
                      ("internal", {"internalClient": RANGE}),
                      ("default_min", {"internalClient": {"maxWireVersion": 25}})):
        yield History("greeting_" + name, (hello("options", doc),))
    for name, entry in (("version", {"internalClient": {"maxWireVersion": "25"}}),
                        ("host", {"hostInfo": True}), ("speculative", {"speculativeAuthenticate": 1}),
                        ("client", {"client": "application"})):
        yield History("greeting_wrong_" + name, (hello("shape", entry, 14),))
    missing = hello("shape", {"internalClient": {"minWireVersion": 0}}, 40414)
    yield History("greeting_missing_max", (missing,))
