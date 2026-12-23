"""Selected database and cluster catalog fields on the 8.0.10+ profile."""

from dataclasses import replace

from . import replica
from .catalog import primary
from .client import simple_commands
from .model import Model
from .placement import Placement, SHARD, WIRE, cursor
from .terms import Contains, Kind, NamespaceIn, Number, SourceReview, Step, fail, require
from .views import Views


STAGE = "$listClusterCatalog"
BALANCE = ("balancingEnabled", "balancingEnabledReason", "autoMergingEnabled", "chunkSize")


def read(db, rule, ns, rows, **opts):
    require(set(opts) <= {"shards", "balancingConfiguration"} and all(v is True for v in opts.values()),
            "documented inclusion switches")
    request = {"aggregate": 1, "pipeline": [{STAGE: opts}, {"$match": {"ns": ns}}], "cursor": {}, "$db": db}
    return Step((*WIRE, rule), request, cursor(rows, NamespaceIn(db)))


def identity(m):
    m.issue({"listCollections": 1, "filter": {"name": m.collection}, "nameOnly": False})
    return m.state.catalog.identity


def describe(m, db=None, p=None, **opts):
    db = db or m.database
    ns = m.database + "." + m.collection
    current = m.state.catalog
    sharded = p is not None and p.key is not None
    require(p is None or p.m is m, "same placement")
    if db not in (m.database, "admin") or not current.exists:
        return read(db, "cluster_catalog.scope", ns, [], **opts)
    require(current.identity is not None, "previous collection identifier")
    row = {"ns": ns, "db": m.database, "type": "collection", "idIndex": Contains(primary()["_id_"]),
           "options": Kind.DOCUMENT, "info": Contains({"readOnly": False, "uuid": current.identity}),
           "sharded": sharded}
    if current.validator is not None:
        row["options"] = Contains({"validator": current.validator})
    absent = []
    rule = "cluster_catalog.default"
    if sharded:
        row["shardKey"] = p.key
        rule = "cluster_catalog.sharded"
    else:
        absent.append("shardKey")
    if opts.get("shards"):
        require(p is not None and sharded, "explicit shard list")
        row["shards"] = [SHARD]
        rule = "cluster_catalog.shards"
    else:
        absent.append("shards")
    if opts.get("balancingConfiguration") and sharded:
        row.update(balancingEnabled=p.eligible(), balancingEnabledReason=Kind.DOCUMENT,
                   autoMergingEnabled=p.auto_merge, chunkSize=Number(p.size))
        rule = "cluster_catalog.configured"
    else:
        absent.extend(BALANCE)
    step = read(db, rule, ns, [Contains(row, tuple(absent))], **opts)
    if rule == "cluster_catalog.configured":
        integer = Contains({"chunkSize": Number(p.size, True)})
        field = Contains({"cursor": Contains({"firstBatch": [integer]})})
        step = replace(step, review=SourceReview("cluster_catalog.balance", field))
    return step


def ordinary():
    m = Model("cluster_catalog_ordinary", "docs", "catalog_cluster_ordinary", profile="replica")
    m.issue({"create": m.collection, "validator": {"x": {"$gte": 0}}})
    identity(m)
    m.steps.append(describe(m))
    m.steps.append(describe(m, "admin"))
    m.steps.append(describe(m, "catalog_cluster_elsewhere"))
    m.issue({"drop": m.collection})
    m.steps.append(describe(m))
    m.issue({"create": m.collection})
    identity(m)
    m.steps.append(describe(m))
    return m.finish()


def view():
    v = Views("cluster_catalog")
    v.issue("base", {"create": "base"})
    name = "filtered"
    ns = v.db + "." + name
    for i in (1, 2):
        pipeline = [{"$match": {"x": i}}]
        v.define(name, "base", pipeline, modify=i == 2)
        row = Contains({"ns": ns, "db": v.db, "type": "view", "info": Contains({"readOnly": True}, ("uuid",)),
                        "options": Contains({"viewOn": "base", "pipeline": pipeline})},
                       ("idIndex", "shardKey", *BALANCE))
        v.steps.append(read(v.db, "cluster_catalog.view", ns, [row]))
    v.drop(name)
    v.steps.append(read(v.db, "cluster_catalog.scope", ns, []))
    return replace(v.finish(), profile="replica")


def invalid():
    for position, command in (("target", "docs"), ("position", 1)):
        m = Model("cluster_catalog_bad_" + position, "docs", "catalog_bad_stage_" + position, profile="replica")
        m.issue({"create": m.collection})
        prefix = [{"$limit": 1}] if command == 1 else []
        req = {"aggregate": command, "pipeline": [*prefix, {STAGE: {}}], "cursor": {}, "$db": m.database}
        m.steps.append(Step((*WIRE, "cluster_catalog.placement"), req, fail()))
        identity(m)
        yield m.finish()


def routed(name):
    p = Placement("catalog_" + name)
    identity(p.m)
    p.m.steps.append(describe(p.m, p=p))
    p.shard()
    p.m.steps.append(describe(p.m, p=p))
    p.m.steps.append(describe(p.m, p=p, shards=True))
    p.m.steps.append(describe(p.m, "admin", p, shards=True))
    return p.finish()


def balancing():
    p = Placement("catalog_balance")
    p.shard()
    identity(p.m)
    for toggle, size in ((False, 256), (True, 512)):
        p.set_options(chunkSize=size, enableAutoMerger=toggle, enableBalancing=toggle)
        p.m.steps.append(describe(p.m, p=p, shards=True, balancingConfiguration=True))
        p.m.steps.append(describe(p.m, p=p))
    return p.finish()


def clients():
    plan = routed("client")
    yield replace(simple_commands(plan.name, "client.cluster_catalog", plan.steps), profile=replica.ROUTER)
