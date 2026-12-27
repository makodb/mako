"""A one-voter cluster parameter catalog, projected through the admin commands."""

from copy import deepcopy
from dataclasses import replace

from . import replica
from .client import ClientHistory
from .secure import Access, SHA256
from .terms import Contains, FreshPassword, History, IfPresent, Kind, Long, NamedParameters, Number, Step
from .terms import OneOf, SourceReview, fail, ok, require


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
    def __init__(self, *, standalone=False):
        require(type(standalone) is bool, "fixed server profile")
        self.standalone = standalone
        self.values = {IMAGES: "off", LIMIT: 0}
        self.modified = set()

    def row(self, name):
        value = self.values[name]
        if name == IMAGES:
            seconds = Number(value, True) if value != "off" else value
            return Contains({"preAndPostImages": Contains({"expireAfterSeconds": seconds})})
        if name in self.modified:
            time = IfPresent(Kind.LOGICAL_TIME) if self.standalone else Kind.LOGICAL_TIME
            return Contains({"readOperations": Long(value), "clusterParameterTime": time})
        return Contains({"readOperations": Number(0, True)})

    def get(self, selector, *, db="admin", reopened=False, omit=None):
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
        if omit is not None:
            require(type(omit) is bool, "boolean omitInFTDC")
            cmd["omitInFTDC"] = omit
            rules.append("cluster.ftdc")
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
        hidden = ("querySettings",) if all_names else ()
        return Step((*WIRE, *rules), cmd, ok(clusterParameters=NamedParameters(rows, all_names, hidden)))

    def set(self, changes, *, db="admin"):
        require(type(changes) is dict and changes and all(key in self.values for key in changes),
                "at least one known parameter")
        cmd = {SET: {k: fields(k, v) for k, v in changes.items()}, "$db": db}
        bad_seconds = changes.get(IMAGES) == "100 seconds"
        require(sum((db != "admin", self.standalone, len(changes) > 1, bad_seconds)) <= 1,
                "isolate rejection conditions")
        for k, v in changes.items():
            if k == LIMIT:
                require(type(v) in (int, Long) and 0 <= v <= 60000, "bounded timeout")
            else:
                require(v == "off" or bad_seconds or type(v) in (int, Long) and 0 < v <= 3600,
                        "bounded image retention")
        require(len(changes) == 1, "compound parameter attempts require a paired readback")
        if db != "admin" or bad_seconds:
            rule = "admin" if db != "admin" else "integer"
            return Step((*WIRE, "cluster." + rule), cmd, fail())
        self.values.update({k: int(v) if type(v) is Long else v for k, v in changes.items()})
        self.modified.update(changes)
        if self.standalone:
            return Step((*WIRE, "cluster.local_set"), cmd, ok(), review=SourceReview("cluster.standalone", fail()))
        return Step((*WIRE, "cluster.set"), cmd, ok())

    def pair(self, changes):
        """A terminal compound attempt. No subsequent request depends on the outcome."""
        require(not self.standalone and type(changes) is dict and set(changes) == set(self.values),
                "two known parameters on a replica")
        require(all(v != self.values[k] for k, v in changes.items()), "distinguishable changes")
        names = [LIMIT, IMAGES]
        old = self.get(names)
        alternatives = []
        for key, value in changes.items():
            candidate = deepcopy(self)
            step = candidate.set({key: value})
            require("cluster.set" in step.rules, "each supplied value is independently valid")
            alternatives.append(candidate.get(names).expect)
        # The setter accepts one parameter at a time. The public text
        # does not supply a tie-break between two valid entries.
        body = {SET: {k: fields(k, v) for k, v in changes.items()}, "$db": "admin"}
        rule = "cluster.one_effect"
        command = Step((*WIRE, rule), body, OneOf((fail(), ok()), agreement="cluster_set"),
                       review=SourceReview("cluster.single", fail()))
        exact = OneOf(tuple(alternatives))
        result = OneOf((old.expect, exact), agreement="cluster_set")
        return command, replace(old, rules=(*old.rules, rule), expect=result,
                                review=SourceReview("cluster.single", old.expect))


def standalones():
    identity = ok(isWritablePrimary=True, isreplicaset=IfPresent(False))
    hello = Step((*WIRE, "cluster.local"), {"hello": 1, "$db": "admin"},
                 replace(identity, absent=(*identity.absent, "setName", "msg", "$clusterTime")))
    for name, value in ((LIMIT, 5000), (IMAGES, 100)):
        s = Catalog(standalone=True)
        steps = (hello, s.set({name: value}), s.get([LIMIT, IMAGES]),
                 s.set({name: 0 if name == LIMIT else "off"}), s.get([IMAGES, LIMIT]))
        yield History("cluster_standalone_" + name, steps)


def protected_setting():
    from .query_settings import Settings

    shapes = Settings("cluster_visibility")
    s = Catalog()
    steps = shapes.m.steps
    # These direct requests do not authorize the creation of a setting.
    forbidden = Contains({**fail(4).fields, "codeName": "NoSuchKey"}, ("clusterParameters",))
    shapes.admin("cluster.protected", {SET: {"querySettings": [{"reject": True}]}}, forbidden)
    shapes.inventory()
    shapes.reject()
    shapes.inventory()
    for query in ("querySettings", [LIMIT, "querySettings", IMAGES]):
        shapes.admin("cluster.protected", {GET: query}, forbidden)
    for omit in (None, True, False):
        all_params = s.get("*", omit=omit)
        steps.append(replace(all_params, rules=(*all_params.rules, "cluster.protected")))
        steps.append(s.get([LIMIT, IMAGES], omit=omit))
    shapes.inventory()
    shapes.remove(by_hash=True)
    shapes.inventory()
    return shapes.finish()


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
                  s.get(IMAGES), *s.pair({LIMIT: 5000, IMAGES: 3600})), "replica")
    s = Catalog()
    yield History("cluster_pair_reverse", (s.set({IMAGES: 100}), s.get([LIMIT, IMAGES]),
                  *s.pair({IMAGES: 3600, LIMIT: 5000})), "replica")
    yield protected_setting()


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
