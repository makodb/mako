"""Additional BSON shapes for the manual's unrestricted comment fields."""

from dataclasses import replace

from . import interrupt, lifecycle, live_quorum, locks, map_option_pairs, map_reduce
from . import node_admin, routing, settings, topology
from .capped import Collection
from .option_pairs import monitored
from .plan_cache import Cache
from .query_settings import Settings
from .terms import Binary, History, ok, require
from .users import Users


PREFIX = "bson_value_"
SUITE = "bson-option-values"
VALUES = {
    "cloneCollectionAsCapped": {"stage": 1}, "convertToCapped": ["threshold", 10],
    "currentOp": "snapshot", "dropConnections": 3, "fsync": "held", "getParameter": "configuration",
    "killOp": {"purpose": "cancel"}, "mapReduce": "map", "planCacheClear": 8,
    "planCacheClearFilters": "release", "planCacheListFilters": {"listing": [1, False]},
    "planCacheSetFilter": "eligible", "replSetGetConfig": ["version", True],
    "rolesInfo": "roles", "setIndexCommitQuorum": ["group", 2], "shutdown": "finish",
    "usersInfo": Binary(b"public"),
}
SETTING = {"reason": "eligible index", "shape": [1, False]}


def tagged(step):
    require(step.command in VALUES, "registered comment command")
    cmd = {**step.request, "comment": VALUES[step.command]}
    return replace(step, request=cmd, rules=(*step.rules, "option.bson_comment"))


def named(plan, suffix, *, rule=None):
    steps = tuple(tagged(s) if s.command in VALUES and (rule is None or rule in s.rules) else s
                  for s in plan.steps)
    return replace(plan, name=PREFIX + suffix, steps=steps)


def cache(space):
    c = Cache(space)
    shape = {"query": {"x": 1}, "sort": {"y": 1}}
    c.set(shape, ["by_x"])
    c.inventory()
    c.clear(shape, plans=True)
    c.inventory()
    c.clear(shape)
    c.inventory()
    c.empty()
    return named(c.finish(), "cache")


def setting(space):
    q = Settings(space)
    q.inventory()
    q.insert_settings(2, {"indexHints": [{"ns": q.namespace, "allowedIndexes": ["by_x"]}],
                          "queryFramework": "classic", "comment": SETTING})
    control = q.m.steps[-1]
    q.m.steps[-1] = replace(control, rules=(*control.rules, "option.setting_comment"))
    q.inventory(debug=True)
    q.read(3)
    q.remove(by_hash=False)
    q.inventory()
    return named(q.finish(), "setting")


def cap(space):
    c = Collection(space)
    for key in (3, 1, 2):
        c.insert(key)
    clone = c.copy("snapshot")
    c.copy()
    for rows in (c, clone):
        rows.stats()
        rows.natural()
    return named(c.m.finish(), "capped")


def mapped(space):
    o = map_reduce.example(space)
    map_option_pairs.inline(o)
    o.read(o.source)
    return named(o.finish(), "mapped")


def catalog(space):
    users = Users(space)
    users.roles.info()
    users.info()
    return named(users.finish(), "catalog")


def admin(space):
    s = settings.Settings(space)
    s.get("logLevel")
    s.m.steps.append(routing.admin("backup.filter", {"currentOp": 1, "ns": "absent.unused"}, ok(inprog=[])))
    s.m.steps.append(node_admin.connections())
    s.get("logLevel")
    return named(s.m.finish(), "admin")


def backup(space):
    b = locks.Barrier(space)
    b.acquire()
    b.status()
    b.release()
    b.status()
    return named(b.finish(), "backup")


def config(space):
    p = topology.Primary(space)
    p.confirm()
    p.config(False)
    p.config(True)
    return named(p.model.finish(), "config")


def cancel():
    return named(interrupt.interrupted(), "interrupt", rule="interrupt.cancel")


def quorum():
    return named(live_quorum.live(), "quorum", rule="quorum.change")


def stop():
    return History(PREFIX + "stop", (tagged(lifecycle.terminate(True)),), lifecycle.PROFILE)


def history(fn, *, driver):
    plan = fn("bson_c" if driver else "bson_w")
    return monitored(plan, "client.bson_comment") if driver else plan


def independent(plan, index):
    return False


def histories(*, driver):
    for fn in (cache, setting, cap, mapped, catalog, admin, backup, config):
        yield history(fn, driver=driver)
    if not driver:
        yield cancel()
        yield quorum()
        yield stop()
