"""A bounded active workload on one member. Individual requests can go unsampled."""

from dataclasses import replace

from . import replica
from .cluster_catalog import identity
from .model import Model
from .placement import cursor
from .query_analyzer import Sampling, STAGE, OFF, full
from .routing import admin
from .terms import Bind, Contains, Kind, NamespaceIn, Ref, SourceReview, WallDelay, WallFloor, ok, require

TTL = 16
SETTINGS = {"queryAnalysisSamplerConfigurationRefreshSecs": 1, "queryAnalysisWriterIntervalSecs": 1,
            "queryAnalysisSampleExpirationSecs": TTL}
ADMIN = NamespaceIn("admin")
EMPTY = cursor([], ADMIN)
WORKLOAD = {"sampler.read", "sampler.write"}
WAITS = {"sampler.ready", "sampler.purge", *WORKLOAD}
PREDICATE = {"x": 7}
START = Ref("before", Kind.WALL_TIME)
EXPIRES = Ref("expires", Kind.WALL_TIME)


def bootstrap():
    return replace(replica.bootstrap(), name=replica.SAMPLING_INIT, profile=replica.SAMPLING)


def progress(s, *, active=False):
    match = {"desc": "query analyzer", "ns": s.ns}
    stages = [{"$currentOp": {"allUsers": True, "localOps": True}}, {"$match": match}]
    fields = {**match, "collUuid": s.m.state.catalog.identity, "startTime": Kind.WALL_TIME}
    for kind in ("Reads", "Writes"):
        for unit in ("Count", "Bytes"):
            fields["sampled" + kind + unit] = Kind.POSITIVE if active else Kind.NONNEGATIVE
    rule = "sampler.counts" if active else "sampler.ready"
    step = admin(rule, {"aggregate": 1, "pipeline": stages, "cursor": {}}, cursor([Contains(fields)], ADMIN))
    return step if active else replace(step, pending=EMPTY)


def listing(options, match):
    stages = [{STAGE: options}, {"$match": match}, {"$limit": 1}]
    return {"aggregate": 1, "pipeline": stages, "cursor": {}}


def event(s, name, identifier, expires):
    require(name in ("find", "update") and s.m.state.catalog.identity, "two observed request classes")
    command = Contains({"filter": PREDICATE}) if name == "find" else Kind.DOCUMENT
    return Contains({"_id": identifier, "collectionUuid": s.m.state.catalog.identity, "ns": s.ns,
                     "cmdName": name, "cmd": command, "expireAt": expires})


def sample(s, name):
    require(s.rate == 50 and name in ("find", "update"), "active sampler")
    if name == "find":
        s.m.issue({"find": s.m.collection, "filter": PREDICATE})
        rule = "sampler.read"
        expires = Bind(EXPIRES.name, EXPIRES.kind)
    else:
        # Matched no-op. Repeating the workload can never add rows or change their values.
        s.m.issue({"update": s.m.collection, "updates": [{"q": PREDICATE, "u": {"$set": {"x": 7}}}]})
        rule = "sampler.write"
        expires = Kind.WALL_TIME
    expected = event(s, name, Bind("sample_" + name, Kind.UUID, fresh=True), expires)
    step = admin(rule, listing({"namespace": s.ns}, {"cmdName": name}), cursor([expected], ADMIN))
    s.m.steps.append(replace(step, pending=EMPTY))


def observe(expiry=False):
    s = Sampling("expiry" if expiry else "workload")
    m = s.m
    m.issue({"insert": m.collection, "documents": [{"_id": 1, "x": 7}]})
    identity(m)
    other = s.ns + "_other"
    sibling = Model("unsampled", m.collection + "_other", m.database, profile="replica")
    sibling.issue({"create": sibling.collection})
    m.steps.extend(sibling.steps)
    s.configure(full(50.0))
    m.steps.append(progress(s))
    if expiry:
        m.steps.append(admin("sampler.elapsed", {"hello": 1}, ok(localTime=Bind(START.name, START.kind))))
    sample(s, "find")
    if not expiry:
        sample(s, "update")
        m.steps.append(progress(s, active=True))
    s.configure(OFF)
    key = Ref("sample_find", Kind.UUID)
    present = cursor([event(s, "find", key, EXPIRES)], ADMIN)
    m.steps.append(admin("sampler.visible", listing({}, {"_id": key}), present))
    m.steps.append(admin("sampler.visible", listing({"namespace": other}, {"_id": key}), EMPTY))
    # A fresh namespace cannot distinguish an alias from an ignored field.
    # Select the other namespace against an already identified live sample.
    if not expiry:
        short = admin("sampler.spelling", listing({"ns": other}, {"_id": key}), present)
        m.steps.append(replace(short, review=SourceReview("sampler.ns_example", EMPTY)))
        both = {"namespace": other, "ns": s.ns}
        m.steps.append(admin("sampler.spelling", listing(both, {"_id": key}), EMPTY))
    if expiry:
        expired = admin("sampler.purge", listing({"namespace": s.ns}, {"_id": key}), EMPTY)
        m.steps.append(replace(expired, pending=present))
        for clock in (WallFloor((EXPIRES,)), WallDelay(START, TTL * 1000)):
            m.steps.append(admin("sampler.elapsed", {"hello": 1}, ok(localTime=clock)))
    return replace(m.finish(), profile=replica.SAMPLING)
