"""An opt-in test command profile. No dependence on server output or clocks."""

from dataclasses import dataclass, replace

from .terms import Bind, Contains, ElapsedMillis, History, IfPresent, Kind, Long, Number, Ref, Step, fail, ok, require

SUITE = "failpoints"
PROFILE = "test-commands"
CONFIGURE = "configureFailPoint"
WAIT = "waitForFailPoint"
POINT = "failCommand"
TEST_COMMANDS = (CONFIGURE, WAIT)
DB = "failpoint_observer"
COLL = "items"
WORKER = "worker"
CONTROL = "control"
OTHER = "other"
LABEL = "RetryableWriteError"
CONCERN = {"code": 91, "errmsg": "Replication is being shut down"}


@dataclass(frozen=True)
class Probe(Step):
    lane: str = WORKER
    dropped: bool = False
    elapsed: ElapsedMillis | None = None


def probe(rule, request, expected, *, lane=WORKER, **kwargs):
    require(lane in (WORKER, CONTROL, OTHER) and "$db" in request, "known connection and database")
    return Probe(("wire.frame", "wire.body", "failpoint." + rule), request, expected, lane=lane, **kwargs)


def ping():
    return {"ping": 1, "$db": "admin"}


def insert(key):
    return {"insert": COLL, "documents": [{"_id": key}], "$db": DB}


def find():
    return {"find": COLL, "filter": {}, "sort": {"_id": 1}, "$db": DB}


def rows(*items):
    batch = [{"_id": i} if type(i) is int else i for i in items]
    return ok(cursor=Contains({"ns": DB + "." + COLL, "id": Long(0), "firstBatch": batch}))


def hello(app):
    client = {"application": {"name": app}, "driver": {"name": "contract", "version": "1"},
              "os": {"type": "Linux"}}
    return {"hello": 1, "client": client, "$db": "admin"}


def setting(mode, data=None):
    request = {CONFIGURE: POINT, "mode": mode}
    if data is not None:
        request["data"] = data
    return {**request, "$db": "admin"}


def listed(enabled):
    names = Contains({CONFIGURE: Contains({})}) if enabled else Contains({}, (CONFIGURE,))
    return probe("startup", {"listCommands": 1, "$db": "admin"}, ok(commands=names), lane=CONTROL)


class Point:
    """One member and one cumulative counter across off and reconfiguration."""

    def __init__(self, name):
        self.name = "failpoint_" + name
        self.count = 0
        self.left = 0
        self.skip = 0
        self.data = {}
        self.clients = {}
        self.steps = []

    def configure(self, mode, **data):
        if mode == "off":
            self.left, self.skip, self.data = 0, 0, {}
        else:
            require(type(data.get("failCommands")) is list and data["failCommands"]
                    and all(type(name) is str for name in data["failCommands"]), "command names")
            require(not set(data) - {"failCommands", "appName", "errorCode", "errorLabels", "blockConnection",
                                     "blockTimeMS", "closeConnection", "writeConcernError"}, "unknown fault")
            require(not data.get("blockConnection") or type(data.get("blockTimeMS")) is int
                    and 0 < data["blockTimeMS"] <= 2000, "bounded delay required")
            require(mode == "alwaysOn" or type(mode) is dict and set(mode) in ({"times"}, {"skip"})
                    and all(type(n) is int and n > 0 for n in mode.values()), "reviewed mode")
            self.left = mode.get("times") if type(mode) is dict else None
            self.skip = mode.get("skip", 0) if type(mode) is dict else 0
            self.data = data
        self.steps.append(probe("configure", setting(mode, data or None),
                                ok(count=Number(self.count, True)), lane=CONTROL))

    def match(self, name, lane):
        data = self.data
        if (self.left == 0 or name == CONFIGURE or name not in data["failCommands"]
                or "appName" in data and self.clients.get(lane) != data["appName"]):
            return False
        if ("writeConcernError" in data and "errorCode" not in data and not data.get("closeConnection")
                and name not in ("insert", "update", "delete")):
            return False
        if self.skip:
            self.skip -= 1
            return False
        self.count += 1
        if self.left is not None:
            self.left -= 1
        return True

    def send(self, request, normal=None, *, lane=WORKER, rule="selection"):
        name = next(iter(request))
        if name == "hello":
            require(lane not in self.clients, "metadata on a fresh connection only")
            self.clients[lane] = request["client"]["application"]["name"]
        normal = normal or ok()
        if not self.match(name, lane):
            self.steps.append(probe(rule, request, normal, lane=lane))
            return
        d = self.data
        elapsed = ElapsedMillis(d["blockTimeMS"]) if d.get("blockConnection") else None
        labels = d.get("errorLabels")
        label_fields = {} if labels is None else {"errorLabels": labels or IfPresent([])}
        close = d.get("closeConnection", False)
        if close:
            rule, result = "close", Contains({"disconnected": True})
            self.clients.pop(lane, None)
        elif "errorCode" in d:
            rule = "error" if rule != "skip" else rule
            result = Contains({**fail(d["errorCode"]).fields, **label_fields}, ("writeConcernError",))
        elif "writeConcernError" in d:
            rule = "concern"
            result = Contains({**normal.fields, "writeConcernError": Contains(d["writeConcernError"]),
                               **label_fields}, ("writeErrors",))
        else:
            require(elapsed is not None, "a measurable effect is required")
            rule, result = "block", normal
        step = probe(rule, request, result, lane=lane, dropped=close, elapsed=elapsed)
        if elapsed is not None and rule != "block":
            step = replace(step, rules=(*step.rules, "failpoint.block"))
        self.steps.append(step)

    def wait(self, *, ahead=False, overlap=False):
        target = self.count + int(ahead)
        req = {WAIT: POINT, "timesEntered": target, "maxTimeMS": 40 if ahead else 2000, "$db": "admin"}
        observation = probe("wait", req, fail(50) if ahead else ok(), lane=CONTROL)
        if overlap:
            prior = self.steps.pop()
            require(bool(prior.elapsed) and prior.lane != CONTROL and not ahead, "overlap a measured wait")
            self.steps.extend([observation, replace(prior, start_before=1)])
        else:
            self.steps.append(observation)

    def read(self, *items):
        require(self.left == 0, "independent read after fault exhaustion")
        self.send(find(), rows(*items), lane=CONTROL, rule="readback")

    def finish(self):
        require(not self.data and self.steps[-1].command in (CONFIGURE, "ping", "find"), "disable before exit")
        return History(self.name, tuple(self.steps), PROFILE)


def catalog_build(*, concurrent):
    """Force one write conflict or let a second socket create the collection first."""
    from . import index_replies

    require(type(concurrent) is bool, "one reviewed conflict case")
    point = "hangBeforeCreateIndexesCollectionCreate" if concurrent else "createIndexesWriteConflict"
    mode = "alwaysOn" if concurrent else {"times": 1}
    control = {"$db": "admin"}
    on = probe("index", {CONFIGURE: point, "mode": mode, **control}, ok(count=Number(0, True)), lane=CONTROL)
    wait = probe("index", {WAIT: point, "timesEntered": 1, "maxTimeMS": 10000, **control}, ok(), lane=CONTROL)
    off = probe("index", {CONFIGURE: point, "mode": "off", **control}, ok(count=Number(1, True)), lane=CONTROL)
    ordinary = index_replies.implicit()
    _, first, plain, detailed, *_ = ordinary.steps
    build = probe("index", first.request, first.expect)
    if concurrent:
        create = {"create": index_replies.NAME, "$db": first.request["$db"]}
        winner = probe("index", create, ok(), lane=CONTROL)
        fields = {**first.expect.fields, "createdCollectionAutomatically": IfPresent(False)}
        build = replace(build, start_before=3, expect=replace(first.expect, fields=fields))
        # The wait is a threshold. One command can enter the same
        # persistent point multiple times before it is disabled.
        release = replace(off, expect=ok(count=Bind("pauseCount", Kind.POSITIVE)))
        disabled = replace(off, expect=ok(count=Ref("pauseCount", Kind.POSITIVE)))
        steps = (on, wait, winner, release, build, disabled)
    else:
        steps = (on, build, wait, off)
    # Check the ordinary index list and its independently wrapped form.
    post = tuple(probe("index", s.request, s.expect, lane=CONTROL) for s in (plain, detailed))
    label = "concurrent" if concurrent else "retry"
    return History("failpoint_index_" + label, (*steps, *post), PROFILE)


def delay_syntax(*, negative):
    """The test command accepts both settings. The affected hello validates the duration."""
    require(type(negative) is bool, "duration test")
    name = "failpoint_block_" + ("negative" if negative else "missing")
    data = {"failCommands": ["hello"], "blockConnection": True}
    if negative:
        data["blockTimeMS"] = -100
    on = probe("block_options", setting("alwaysOn", data), ok(count=Number(0, True)), lane=CONTROL)
    greeting = {"hello": 1, "$db": "admin"}
    bad = Contains({**fail(72).fields, "codeName": "InvalidOptions"}, ("isWritablePrimary",))
    rejected = probe("block_options", greeting, bad)
    off = probe("configure", setting("off"), ok(count=Number(1, True)), lane=CONTROL)
    ready = probe("block_options", greeting, ok(isWritablePrimary=True))
    return History(name, (on, rejected, off, ready), PROFILE)


def shorter_deadline():
    """An interruptible operation has a shorter server deadline than the requested delay."""
    point = Point("block_deadline")
    point.configure({"times": 1}, failCommands=["insert"], blockConnection=True, blockTimeMS=1000)
    require(point.match("insert", WORKER), "consume the single delayed operation")
    expired = Contains({**fail(50).fields, "codeName": "MaxTimeMSExpired"}, ("writeErrors", "writeConcernError"))
    point.steps.append(probe("block_deadline", {**insert(1), "maxTimeMS": 100}, expired))
    point.wait()
    point.configure("off")
    point.read()
    point.send(insert(2), ok(n=Number(1, True)), rule="readback")
    point.read(2)
    return point.finish()


def histories():
    disabled = probe("startup", setting("alwaysOn", {"failCommands": ["ping"], "errorCode": 2}),
                     fail(59), lane=CONTROL)
    yield History("failpoint_default", (listed(False), disabled, probe("selection", ping(), ok())))
    yield catalog_build(concurrent=False)
    yield catalog_build(concurrent=True)
    yield delay_syntax(negative=False)
    yield delay_syntax(negative=True)
    yield shorter_deadline()
    p = Point("finite")
    p.steps.append(listed(True))
    p.configure({"times": 2}, failCommands=["find", "insert"], errorCode=2)
    p.wait(ahead=True)
    p.send(ping())
    p.send(insert(1))
    p.wait()
    p.send(find())
    p.send(insert(2), ok(n=Number(1, True)))
    p.wait()
    p.configure("off")
    p.read(2)
    yield p.finish()

    p = Point("replace")
    p.configure("alwaysOn", failCommands=["ping", CONFIGURE], errorCode=2)
    p.send(ping())
    p.send(ping(), lane=OTHER)
    p.configure({"times": 1}, failCommands=["find"], errorCode=2)
    p.send(ping())
    p.send(find())
    p.wait()
    p.configure("off", failCommands=["ping"], errorCode=2)
    p.send(ping())
    yield p.finish()

    p = Point("skip")
    p.configure({"skip": 1}, failCommands=["ping"], errorCode=2)
    p.send(find(), rows())
    for _ in range(3):
        p.send(ping(), rule="skip")
    p.configure("off")
    p.send(ping())
    yield p.finish()

    p = Point("client")
    p.send(hello("first"), rule="client")
    p.send(hello("second"), lane=OTHER, rule="client")
    p.configure({"times": 1}, failCommands=["ping"], appName="first", errorCode=2)
    for lane in (OTHER, CONTROL, WORKER, WORKER):
        p.send(ping(), lane=lane)
    p.configure("off")
    yield p.finish()

    p = Point("handshake")
    p.configure({"times": 1}, failCommands=["hello"], appName="first", errorCode=2)
    p.send(hello("second"), lane=OTHER, rule="client")
    p.send(hello("first"))
    p.configure("off")
    p.send(ping(), lane=OTHER)
    yield p.finish()

    for tag, labels in (("explicit", [LABEL]), ("empty", [])):
        p = Point("labels_" + tag)
        p.configure({"times": 1}, failCommands=["insert"], errorCode=91, errorLabels=labels)
        p.send(insert(1))
        p.configure("off")
        p.read()
        yield p.finish()

    update = {"update": COLL, "updates": [{"q": {"_id": 1}, "u": {"$set": {"v": 2}}}], "$db": DB}
    delete = {"delete": COLL, "deletes": [{"q": {"_id": 1}, "limit": 1}], "$db": DB}
    for request, after in ((insert(1), (1,)), (update, ({"_id": 1, "v": 2},)), (delete, ())):
        name = next(iter(request))
        p = Point("concern_" + name)
        if name != "insert":
            p.send(insert(1), ok(n=Number(1, True)), rule="readback")
        p.configure({"times": 1}, failCommands=[name, "find"], writeConcernError=CONCERN, errorLabels=[LABEL])
        p.send(find(), rows(*(() if name == "insert" else (1,))), rule="concern")
        p.send(request, ok(n=Number(1, True)))
        p.configure("off")
        p.read(*after)
        yield p.finish()

    p = Point("error_precedence")
    p.configure({"times": 1}, failCommands=["insert"], errorCode=2, writeConcernError=CONCERN)
    p.send(insert(1))
    p.configure("off")
    p.read()
    yield p.finish()

    p = Point("disconnect")
    p.configure({"times": 2}, failCommands=["insert", "find"], closeConnection=True, errorCode=2,
                writeConcernError=CONCERN)
    p.send(insert(1))
    p.send(find(), lane=OTHER)
    p.wait()
    p.configure("off")
    p.read()
    yield p.finish()

    p = Point("delay")
    p.configure({"times": 1}, failCommands=["ping"], blockConnection=True, blockTimeMS=500)
    p.send(ping())
    p.wait(overlap=True)
    p.configure({"times": 1}, failCommands=["insert"], blockConnection=True, blockTimeMS=80,
                errorCode=91, errorLabels=[LABEL])
    p.send(insert(1))
    p.configure("off")
    p.read()
    yield p.finish()
