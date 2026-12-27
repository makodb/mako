"""Collection validation on known clean data in private standalone and replica profiles."""

from dataclasses import replace

from .client import simple_commands
from .index_cases import collection
from .locks import admin
from .terms import Bind, Contains, IfPresent, Kind, Long, Number, OneOf, Ref, SourceReview, Step, fail, ok, require


MODES = {"full", "metadata", "background", "checkBSONConformance", "repair"}
ROWS = [{"_id": 1, "value": 5}, {"_id": 2, "value": 5}, {"_id": 3, "value": 3}]
INDEX = {"key": {"value": 1}, "name": "by_value"}


def rejection(options, replica=False):
    require(set(options) <= MODES and all(type(v) is bool for v in options.values()), "validation flags")
    enabled = {key for key, value in options.items() if value}
    if ("metadata" in enabled and len(enabled) > 1) or {"repair", "checkBSONConformance"} <= enabled:
        return "inspect.conflict"
    if replica and "repair" in enabled:
        return "inspect.repair"
    return None


def clean(ns, full):
    count = Number(len(ROWS), True)
    zero = Number(0, True)
    fields = {"valid": True, "repaired": False, "errors": [], "nrecords": count, "nIndexes": Number(2, True),
              "nInvalidDocuments": zero, "nNonCompliantDocuments": zero, "ns": ns,
              "uuid": Ref("collection_id", Kind.UUID)}
    if full:
        names = ["_id_", INDEX["name"]]
        fields["keysPerIndex"] = dict.fromkeys(names, count)
        fields["indexDetails"] = {name: Contains({"valid": True}) for name in names}
    return ok(**fields)


def setup(name):
    m = collection("inspect_" + name, ROWS)
    m.issue({"createIndexes": m.collection, "indexes": [INDEX]})
    identity(m, Bind)
    return m


def identity(m, handle):
    info = Contains({"uuid": handle("collection_id", Kind.UUID)})
    row = Contains({"name": m.collection, "type": "collection", "info": info})
    cmd = {"listCollections": 1, "filter": {"name": m.collection}, "$db": m.database}
    result = ok(cursor=Contains({"ns": m.database + ".$cmd.listCollections", "id": Long(0), "firstBatch": [row]}))
    m.steps.append(Step(("wire.body", "wire.frame", "inspect.identity"), cmd, result))


def examine(m, flags, replica=False):
    problem = rejection(flags, replica)
    review = None
    if problem:
        rules, expect = [problem], fail()
    elif flags.get("metadata"):
        rules = ["inspect.metadata"]
        expect = ok(valid=True, repaired=IfPresent(False), errors=IfPresent([]))
    else:
        rules = ["inspect.identity", "inspect.healthy"]
        background = "inspect.member_scan" if replica else "inspect.standalone"
        for flag, rule in (("full", "inspect.full"), ("checkBSONConformance", "inspect.bson"),
                           ("background", background), ("repair", "inspect.repair")):
            if flags.get(flag):
                rules.append(rule)
        expect = clean(m.database + "." + m.collection, flags.get("full", False))
        if background in rules and not replica:
            rules.remove("inspect.healthy")
            public = replace(expect, fields={**expect.fields, "uuid": Kind.UUID})
            review = SourceReview("inspect.background", public)
            unavailable = fail(115)
            unsupported = replace(unavailable, fields={**unavailable.fields, "codeName": "CommandNotSupported",
                                                       "uuid": IfPresent(expect.fields["uuid"])})
            expect = OneOf((expect, unsupported))
    cmd = {"validate": m.collection, **flags, "$db": m.database}
    m.steps.append(Step(("wire.body", "wire.frame", *rules), cmd, expect, review=review))
    if review:
        identity(m, Ref)


def finish(m):
    m.issue({"find": m.collection, "sort": {"_id": 1}})
    m.issue({"listIndexes": m.collection})
    return m.finish()


def histories():
    for name in sorted(MODES):
        m = setup(name)
        if name == "background":
            m.steps.append(admin("storage.flush", {"fsync": 1, "lock": False}, ok()))
        examine(m, {name: True})
        yield finish(m)
    m = setup("false")
    examine(m, {flag: False for flag in ("background", "full", "checkBSONConformance", "repair")})
    yield finish(m)
    for field in ("full", "background", "checkBSONConformance", "repair"):
        m = setup("metadata_" + field)
        examine(m, {"metadata": True, field: True})
        yield finish(m)
    m = setup("repair_conformance")
    examine(m, {"repair": True, "checkBSONConformance": True})
    yield finish(m)
    m = setup("replica")
    examine(m, {"repair": True}, replica=True)
    examine(m, {"full": True}, replica=True)
    yield replace(finish(m), profile="replica")
    m = setup("member_scan")
    m.steps.append(admin("storage.flush", {"fsync": 1, "lock": False}, ok()))
    examine(m, {"background": True}, replica=True)
    yield replace(finish(m), profile="replica")


def client():
    m = setup("driver")
    examine(m, {"metadata": True})
    examine(m, {"full": True})
    m.issue({"find": m.collection, "sort": {"_id": 1}})
    return simple_commands("inspect", "client.inspect", m.finish().steps)
