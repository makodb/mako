"""Bounded OP_MSG response streams on one connection per history."""

from dataclasses import dataclass, replace

from . import replica, stable_client
from .client import Client
from .model import Model
from .terms import Bind, Contains, History, Kind, Long, Ref, Step, fail, ok, require


ALLOWED = 1 << 16
WAIT_MS = 100
# The timing check tolerates 5 ms of timer resolution per awaited message.
TIMER_TOLERANCE_MS = 5
PROFILES = ("standalone", "replica", replica.ROUTER)


@dataclass(frozen=True)
class Turn(Step):
    # A logical response. Send the request only when the previous reply
    # gave the client its turn back. A bounded hello can end by disconnect.
    terminal: bool = False
    close: bool = False
    wait_ms: int = 0

    def __post_init__(self):
        require(self.command in ("hello", "getMore") and self.flags in (0, ALLOWED, ALLOWED | 1)
                and not self.sequence and self.expect is not None and not self.pending and not self.review,
                "bounded exhaust turn")
        require(not self.close or (self.command == "hello" and not self.terminal), "cancel a streaming hello")
        require(self.wait_ms == (WAIT_MS if self.command == "hello" else 0), "quiescent hello interval")

    def minimum_wait_ms(self):
        return max(0, self.wait_ms - TIMER_TOLERANCE_MS)


def rows():
    return [{"_id": i, "v": 10 * i} for i in range(9)]


def cursor(profile, aggregate, *, label=None):
    require(profile in PROFILES, "single server, primary or router")
    if label is None:
        label = ("aggregate_" if aggregate else "find_") + profile
    m = Model("exhaust_" + label, "flow_" + label)
    name = m.collection
    m.issue({"insert": name, "documents": rows()}, sequence="documents")
    if aggregate:
        handle = m.issue({"aggregate": name, "pipeline": [{"$sort": {"_id": -1}}],
                          "cursor": {"batchSize": 2}})
    else:
        handle = m.issue({"find": name, "sort": {"_id": 1}, "batchSize": 2})

    def advance(cursor):
        following = m.issue({"getMore": cursor, "collection": name, "batchSize": 2})
        step = m.steps[-1]
        rules = (*step.rules, "wire.exhaust", "exhaust.cursor")
        if aggregate:
            rules += ("wire.checksum",)
        m.steps[-1] = Turn(rules, step.request, step.expect, flags=ALLOWED | int(aggregate),
                           terminal=following is None)
        return following

    for _ in range(4):
        last = handle
        handle = advance(handle)
    require(handle is None, "short final batch")
    advance(last)
    m.issue({"ping": 1})
    return replace(m.finish(), profile=profile)


def greetings(profile):
    require(profile in PROFILES, "stable topology")
    rules = ("wire.frame", "wire.body", "exhaust.version")
    body = {"hello": 1, "$db": "admin"}
    version = {"processId": Ref("process", Kind.OBJECT_ID), "counter": Ref("counter", Kind.COUNTER)}
    fresh = {key: Bind(ref.name, ref.kind) for key, ref in version.items()}
    first = Step(rules, body, ok(topologyVersion=Contains(fresh), isWritablePrimary=True))
    ready = ok(topologyVersion=Contains(version), isWritablePrimary=True)
    pair = {"topologyVersion": version, "maxAwaitTimeMS": Long(WAIT_MS)}
    invalid = [Step((*rules[:2], "exhaust.pair"), {**body, key: value}, fail()) for key, value in pair.items()]
    yield History("hello_pair_" + profile, (first, *invalid, Step(rules, body, ready)), profile)
    request = {**body, **pair}
    one = Turn((*rules, "exhaust.await"), request, ready, wait_ms=WAIT_MS, terminal=True)
    stream = Turn((*rules, "wire.exhaust", "exhaust.await"), request, ready, flags=ALLOWED, wait_ms=WAIT_MS)
    yield History("hello_stream_" + profile, (first, one, stream, stream, replace(stream, close=True)), profile)


def histories():
    return [h for profile in PROFILES
            for h in (cursor(profile, False), cursor(profile, True), *greetings(profile))]


def clients():
    for profile in PROFILES:
        c = Client("exhaust_" + profile)
        c.call("find_with_opts", {"filter": {}, "opts": {"exhaust": True, "limit": 1}},
               ("client.exhaust_limit",), [], local_command="find", success=False,
               rows=[], error=Contains({"domain": "other", "message": Kind.NONEMPTY}))
        c.insert(rows(), many=True)
        c.find({}, sort={"_id": 1}, batchSize=2)
        call = c.calls.pop()
        args = {**call.request, "opts": {**call.request["opts"], "exhaust": True}}
        events = []
        for event in call.expect.fields["events"]:
            command = event["command"]
            events.append({**event, "command": replace(command, absent=(*command.absent, "exhaust"))})
        expect = replace(call.expect, fields={**call.expect.fields, "events": events})
        c.calls.append(replace(call, request=args, expect=expect, rules=(*call.rules, "client.exhaust")))
        c.find({"_id": 8})
        yield from stable_client.ordinary([replace(c.finish(), profile=profile)])
