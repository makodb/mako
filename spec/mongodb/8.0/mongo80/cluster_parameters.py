"""A one-voter cluster parameter catalog, projected through the admin commands."""

from copy import deepcopy
from dataclasses import replace

from . import replica
from .client import ClientHistory
from .secure import Access, SHA256
from .terms import Contains, FreshPassword, History, IfPresent, Kind, Long, NamedParameters, Number, Step
from .terms import fail, ok, require


GET = "getClusterParameter"
SET = "setClusterParameter"
IMAGES = "changeStreamOptions"
LIMIT = "defaultMaxTimeMS"
WIRE = ("wire.frame", "wire.body")


def fields(name, value):
    if name == LIMIT:
        return {"readOperations": value}
    require(name == IMAGES, "known parameter")
    return {"preAndPostImages": {"expireAfterSeconds": value}}


class Catalog:
    def __init__(self):
        self.values = {IMAGES: "off", LIMIT: 0}
        self.modified = set()

    def row(self, name):
        value = self.values[name]
        if name == IMAGES:
            seconds = Number(value, True) if value != "off" else value
            return Contains({"preAndPostImages": Contains({"expireAfterSeconds": seconds})})
        if name in self.modified:
            return Contains({"readOperations": Long(value), "clusterParameterTime": Kind.LOGICAL_TIME})
        return Contains({"readOperations": Number(0, True)})

    def get(self, selector, *, db="admin", reopened=False):
        require(type(selector) in (str, list), "named or multiple parameters")
        all_names = selector == "*"
        selected = list(self.values) if all_names else [selector] if type(selector) is str else list(selector)
        require(selected and all(type(s) is str and s in self.values for s in selected)
                and len(set(selected)) == len(selected), "distinct known parameters")
        cmd = {GET: list(selector) if type(selector) is list else selector, "$db": db}
        if db != "admin":
            require(not reopened, "isolate database scope")
            return Step((*WIRE, "cluster.admin"), cmd, fail())
        rules = ["cluster.get"]
        if all_names:
            rules.append("cluster.all")
        elif type(selector) is list:
            rules.append("cluster.list")
        if reopened:
            require(self.modified.issuperset(selected), "reopened values must have been set")
            rules.append("cluster.persist")
        rows = {}
        for name in selected:
            rules.append("cluster.limit" if name == LIMIT else "cluster.images")
            rows[name] = self.row(name)
        return Step((*WIRE, *rules), cmd, ok(clusterParameters=NamedParameters(rows, all_names)))

    def set(self, changes, *, db="admin", standalone=False):
        require(type(changes) is dict and changes and all(key in self.values for key in changes),
                "at least one known parameter")
        cmd = {SET: {k: fields(k, v) for k, v in changes.items()}, "$db": db}
        bad_seconds = changes.get(IMAGES) == "100 seconds"
        require(sum((db != "admin", standalone, len(changes) > 1, bad_seconds)) <= 1,
                "isolate rejection conditions")
        for k, v in changes.items():
            if k == LIMIT:
                require(type(v) in (int, Long) and 0 <= v <= 60000, "bounded timeout")
            else:
                require(v == "off" or bad_seconds or type(v) in (int, Long) and 0 < v <= 3600,
                        "bounded image retention")
        if db != "admin" or standalone or len(changes) > 1 or bad_seconds:
            rule = ("admin" if db != "admin" else "standalone" if standalone else
                    "single" if len(changes) > 1 else "integer")
            return Step((*WIRE, "cluster." + rule), cmd, fail())
        self.values.update({k: int(v) if type(v) is Long else v for k, v in changes.items()})
        self.modified.update(changes)
        return Step((*WIRE, "cluster.set"), cmd, ok())


def standalones():
    identity = ok(isWritablePrimary=True, isreplicaset=IfPresent(False))
    hello = Step((*WIRE, "cluster.local"), {"hello": 1, "$db": "admin"},
                 replace(identity, absent=(*identity.absent, "setName", "msg")))
    for name, value in ((LIMIT, 5000), (IMAGES, 100)):
        yield History("cluster_standalone_" + name, (hello, Catalog().set({name: value}, standalone=True)))


def histories():
    s = Catalog()
    yield History("cluster_limit", (s.get(LIMIT), s.set({LIMIT: 5000}), s.get(LIMIT),
                  s.set({LIMIT: Long(12000)}), s.get(LIMIT), s.set({LIMIT: 0}), s.get(LIMIT)), "replica")
    s = Catalog()
    yield History("cluster_retention", (s.get(IMAGES), s.set({IMAGES: 100}), s.get(IMAGES),
                  s.set({IMAGES: Long(3600)}), s.get(IMAGES), s.set({IMAGES: "off"}), s.get(IMAGES)), "replica")
    s = Catalog()
    yield History("cluster_select", (s.set({LIMIT: 5000}), s.set({IMAGES: 100}),
                  s.get([IMAGES, LIMIT]), s.get([LIMIT, IMAGES]), s.get("*"), s.get([IMAGES])), "replica")
    s = Catalog()
    yield History("cluster_rejections", (s.set({IMAGES: 100}), s.get(IMAGES, db="work"),
                  s.set({IMAGES: "off"}, db="work"), s.get(IMAGES), s.set({IMAGES: "100 seconds"}),
                  s.get(IMAGES), s.set({LIMIT: 5000, IMAGES: 3600}), s.get([LIMIT, IMAGES])), "replica")


def recovery():
    s = Catalog()
    primary = replace(replica.bootstrap().steps[1], reopen_before=True)
    keys = [IMAGES, LIMIT]
    return History("cluster_restart", (s.set({IMAGES: 100}), s.set({LIMIT: 5000}), s.get(keys),
                   Step((*WIRE, "storage.flush"), {"fsync": 1, "$db": "admin"}, ok()),
                   primary, s.get(keys, reopened=True)), "replica")


def clients():
    s = Catalog()
    yield replica.simple_admin("cluster-parameters", "client.cluster", (
        s.set({LIMIT: 5000}), s.get(LIMIT), s.set({IMAGES: 100}), s.get([LIMIT, IMAGES]), s.get("*")))


def permissions():
    app, s = Access(replica=True), Catalog()
    app.bootstrap()
    for name, action in (("reader", GET), ("writer", SET)):
        grants = [{"resource": {"cluster": True}, "actions": [action]}]
        app.send("client.cluster_grant", "admin", {"createRole": name, "roles": [], "privileges": grants}, ok())
        app.send("client.cluster_grant", "admin", {"createUser": name, "pwd": FreshPassword(),
                 "mechanisms": [SHA256], "roles": [name]}, ok())
    for slot, principal in enumerate(("writer", "reader")):
        app.login("admin", principal, slot)
        info = {"authenticatedUsers": [{"user": principal, "db": "admin"}],
                "authenticatedUserRoles": [{"role": principal, "db": "admin"}]}
        app.send("client.secure_identity", "admin", {"connectionStatus": 1}, ok(authInfo=Contains(info)))
    for slot, change in ((0, 5000), (1, None), (1, 12000), (0, None), (1, None)):
        candidate = deepcopy(s)
        step = candidate.get(LIMIT) if change is None else candidate.set({LIMIT: change})
        allowed = step.command == (SET, GET)[slot]
        if allowed:
            s = candidate
        app.slot = slot
        cmd = dict(step.request)
        db = cmd.pop("$db")
        app.send("client.cluster_access", db, cmd, step.expect if allowed else fail(13), allowed=allowed)
    return ClientHistory("driver-cluster-permissions", tuple(app.calls), replica.SECURE)
