"""Give an unsupported write concern a matched control on the same connection."""

from dataclasses import replace

from . import (cluster_parameters, concern_options, database_hash, defaults, diagnostics, internal_info,
               locks, logging, logout, maintenance, metadata, oplog, placement, placement_cases, plan_cache,
               profiling, query_settings, range_cases, range_size, replica, roles, routing, routing_admin,
               sessions, settings, statistics, status_options, topology, usage, users, write_block)
from .model import Model
from .terms import History, Step, ok, require

SUITE = "concern-rejections"
RULE = "wc.unsupported"


def rejection(step):
    require(type(step) is Step and not (step.invalid_type or step.sequence or step.flags or step.pending
            or step.on_member or step.reopen_before or step.start_before), "plain command control")
    return concern_options.unsupported(step.request, {"w": 1}, RULE)


def paired(plan, *commands):
    """Insert one rejection before the first selected operation, then execute the original command."""
    pending, steps = set(commands), []
    require(pending and len(pending) == len(commands), "distinct rejection checks")
    for step in plan.steps:
        if step.command in pending:
            steps.append(rejection(step))
            pending.remove(step.command)
        steps.append(step)
    require(not pending, f"missing control in {plan.name}")
    return replace(plan, name="wc_pair_" + plan.name, steps=tuple(steps))


def inspection():
    for plan in diagnostics.histories():
        yield paired(plan, plan.steps[0].command)
    m = Model("inspect", "items")
    m.issue({"hello": 1})
    m.steps.append(status_options.status({}, False, 0))
    yield paired(m.finish(), "hello", "serverStatus")
    m = logging.Logging("wc")
    m.read("*")
    yield paired(m.m.finish(), "getLog")
    yield paired(usage.Usage("wc").finish(), "top")
    yield paired(logout.empty(), "logout")
    m = settings.Settings("wc")
    m.get("logLevel")
    m.set("logLevel", 1)
    m.get("logLevel")
    m.set("logLevel", 0)
    m.get("logLevel")
    yield paired(m.m.finish(), "getParameter", "setParameter")


def catalog():
    r = roles.Roles("wc")
    r.info()
    r.add("role.invalidate", {"invalidateUserCache": 1}, ok(), db="admin")
    r.info()
    yield paired(r.finish(), "rolesInfo", "invalidateUserCache")
    u = users.Users("wc")
    u.info()
    yield paired(u.finish(), "usersInfo")
    size = range_size.RangeSize("wc")
    m = size.model
    size.measure(estimate=False)
    statistics.collection(m)
    statistics.database(m)
    m.issue({"listDatabases": 1, "filter": {"name": m.database}, "nameOnly": True})
    m.issue({"listCollections": 1, "filter": {"name": m.collection}, "nameOnly": True})
    m.issue({"listIndexes": m.collection})
    m.issue({"validate": m.collection, "full": False})
    m.steps.append(metadata.check_metadata({(m.database, m.collection): m.state.catalog}, m.database, m.collection))
    yield paired(m.finish(), "dataSize", "collStats", "dbStats", "listDatabases", "listCollections",
                 "listIndexes", "validate", "validateDBMetadata")
    h = database_hash.DatabaseHash("catalog_hash_wc")
    h.measure()
    h.measure()
    yield paired(History("hash", tuple(h.steps)), "dbHash")


def operations():
    cache = plan_cache.Cache("wc")
    cache.inventory()
    cache.set({"query": {"x": 1}}, [{"x": 1}])
    cache.inventory()
    cache.clear(plans=True)
    cache.clear()
    cache.inventory()
    yield paired(cache.finish(), "planCacheListFilters", "planCacheSetFilter", "planCacheClear", "planCacheClearFilters")
    b = locks.Barrier("wc")
    b.status()
    b.acquire()
    b.status()
    b.release()
    b.status()
    yield paired(b.finish(), "currentOp", "fsync", "fsyncUnlock")
    yield paired(History("locks", (internal_info.locks(),)), "lockInfo")
    yield paired(maintenance.foreground("wc"), "compact", "reIndex")
    b = maintenance.Background("wc_once")
    b.start(once=True)
    maintenance.observe(b.model)
    yield paired(b.model.finish(), "autoCompact")
    for name in ("killCursors", "getMore"):
        m = Model("cursor_" + name, "items", "catalog_wc_" + name)
        c = m.collection
        m.issue({"insert": c, "documents": [{"_id": 1}, {"_id": 2}]})
        handle = m.issue({"find": c, "sort": {"_id": 1}, "batchSize": 1})
        if name == "killCursors":
            m.issue({name: c, "cursors": [handle]})
        else:
            m.issue({name: handle, "collection": c})
        m.issue({"find": c, "sort": {"_id": 1}})
        yield paired(m.finish(), name)


def local():
    p = profiling.Profiler("wc")
    p.configure(-1)
    yield paired(p.finish(), "profile")
    disabled = routing.admin("route.disabled", {"shardingState": 1}, ok(enabled=False))
    yield paired(History("sharding_state", (disabled,)), "shardingState")


def replication():
    d = defaults.Defaults("wc")
    d.get()
    yield paired(d.model.finish(), "getDefaultRWConcern")
    s = sessions.Sessions("wc")
    a, b = s.start(), s.start()
    s.manage("refreshSessions", a, b)
    s.manage("endSessions", a)
    s.manage("killSessions", b)
    yield paired(s.finish(), "startSession", "refreshSessions", "endSessions", "killSessions")
    for command in ("killAllSessions", sessions.PATTERNS):
        s = sessions.Sessions("wc_" + command)
        user = s.start()
        selected = (user,) if command == sessions.PATTERNS else ()
        s.terminate_all(command, *selected)
        yield paired(s.finish(), command)
    p = topology.Primary("wc")
    p.confirm()
    p.config(True)
    p.status()
    p.reconfigure(region="east")
    p.confirm()
    p.config(True)
    p.hello()
    yield paired(p.model.finish(), "replSetGetConfig", "replSetGetStatus", "replSetReconfig")
    plan = History("oplog", (oplog.resize(hours=1.5), oplog.retention(1.5)), "replica")
    yield paired(plan, "replSetResizeOplog")
    yield paired(next(write_block.histories()), "setUserWriteBlockMode")
    limits = cluster_parameters.Catalog()
    key = cluster_parameters.LIMIT
    plan = History("parameters", (limits.get(key), limits.set({key: 5000}), limits.get(key),
                                  limits.set({key: 0}), limits.get(key)), "replica")
    yield paired(plan, "getClusterParameter", "setClusterParameter")
    q = query_settings.Settings("wc")
    q.hinted()
    q.inventory()
    q.explain()
    q.remove(by_hash=True)
    q.inventory()
    yield paired(q.finish(), "setQuerySettings", "explain", "removeQuerySettings")


def routed():
    plan = History("identity", (routing.identity(), routing.listing()), replica.ROUTER)
    yield paired(plan, "isdbgrid", "listShards")
    yield paired(placement.balancer(), "balancerStart", "balancerStop", "balancerStatus")
    p = placement_cases.normal("wc_balance")
    p.m.steps.append(placement.compliance(p.ns, placement.DEFAULT_SIZE))
    p.configure(enableBalancing=False)
    p.configure(enableBalancing=True)
    p.m.steps.append(placement.consistency(p.ns, p.db, p.c, checkIndexes=True))
    yield paired(range_cases.finish(p), "balancerCollectionStatus", "configureCollectionBalancing",
                 "checkMetadataConsistency")
    yield paired(routing_admin.refresh("wc"), "flushRouterConfig")
    yield paired(range_cases.membership("wc"), "addShardToZone", "updateZoneKeyRange", "removeShardFromZone")
    p = range_cases.Chunks("wc")
    p.merge_all()
    p.split(0)
    p.split(10)
    p.split(20)
    p.insert((1, 4), (2, 15))
    p.merge(0, 20)
    yield paired(range_cases.finish(p), "mergeAllChunksOnShard", "split", "mergeChunks")


def histories():
    yield from inspection()
    yield from catalog()
    yield from operations()
    yield from local()
    yield from replication()
    yield from routed()
