"""Shape selection, index-filter preservation and setting lifecycle contrasts."""

from copy import deepcopy
from dataclasses import replace

from .declared_catalog import rejected as outer_rejection
from .operator_trials import WIRE, failure
from .option_pairs import monitored, rejection
from .plan_cache import Cache
from .query_settings import Settings
from .terms import History, Step, require


SUITE = "shape-option-types"
COMPONENTS = ("query", "sort", "projection", "collation")
COMMANDS = ("planCacheClear", "planCacheSetFilter", "planCacheClearFilters")
HINT = "settings.indexHints[]."
SETTINGS = (*(HINT + k for k in ("ns", "ns.db", "ns.coll", "allowedIndexes")),
            "settings.queryFramework", "settings.reject")


def cache_case(label, space, command, path, *, value=False):
    c = Cache(space)
    full = {"query": {"x": 1}, "sort": {"y": -1}, "projection": {"y": 1}, "collation": {"locale": "fr"}}
    # A competing filter differs only in collation.
    c.set({k: v for k, v in full.items() if k != "collation"}, ["by_y"])
    c.set(full, ["by_x"])
    c.inventory()
    target = {**full, "query": {"x": 4}}
    if command == "planCacheSetFilter":
        c.set(target, ["by_y", "by_x"])
    else:
        c.clear(target, plans=command == "planCacheClear")
    steps = c.model.steps
    control = steps[-1]
    require(control.command == command, "matching cache command")
    if value:
        require(path == "query", "published predicate errors")
        unknown = {"x": {"$no_such_op": 1}}
        unbound = {"x": 4, "$expr": {"$eq": ["$x", "$$unbound"]}}
        plans = command == "planCacheClear"
        invalid = {**control.request, "query": unknown if plans else unbound}
        bad = Step((*WIRE, "option.cache_predicate"), invalid, failure(2 if plans else None))
    else:
        bad = rejection(WIRE, control.request, path, "option.cache_type")
    steps.insert(-2, bad)
    c.inventory()
    c.empty()
    return replace(c.finish(), name=label)


def missing_query(label, space):
    c = Cache(space)
    c.set({"query": {"x": 1}}, ["by_x"])
    for name, doc in (("sort", {"x": 1}), ("projection", {"y": 1})):
        c.add("option.cache_required", {"planCacheClear": c.collection, name: doc}, failure(2))
        c.inventory()
        c.clear({"query": {"x": 2}, name: doc}, plans=True)
        c.inventory()
    c.clear(plans=True)
    c.inventory()
    c.empty()
    return replace(c.finish(), name=label)


def setting_case(label, space, path, *, value=False):
    q = Settings(space)
    rejected = path == "settings.reject"
    q.inventory()
    if rejected:
        q.reject()
    else:
        q.hinted()
    steps = q.m.steps
    control = steps[-1]
    if value:
        request = deepcopy(control.request)
        if rejected:
            request["settings"]["reject"] = False
        else:
            require(path == "settings.queryFramework", "invalid framework")
            request["settings"]["queryFramework"] = "unsupported"
        bad = Step((*WIRE, "option.shape_value"), request, failure(None))
    elif path == "settings.indexHints":
        # The manual tables name only the inner fields of the array.
        bad = outer_rejection(control, path, "option.shape_type")
    else:
        bad = rejection(WIRE, control.request, path, "option.shape_type")
    steps.insert(-2, bad)
    q.inventory(debug=True)
    q.read(3)
    q.remove(by_hash=False)
    q.inventory()
    q.read(3)
    return replace(q.finish(), name=label)


def independent(plan, index):
    name = plan.name.removeprefix("driver-")
    if name.startswith("shape_type_setQuerySettings_"):
        # Step five binds the hash required by the subsequent inventory.
        return index > 2 and index != 5
    if name.endswith("_missing_query"):
        return index > 3
    return index > 4


def cases():
    for cmd in COMMANDS:
        for path in COMPONENTS + (("indexes",) if cmd == "planCacheSetFilter" else ()):
            yield cmd + "_" + path, cache_case, (cmd, path), {}
        yield cmd + "_predicate", cache_case, (cmd, "query"), {"value": True}
    yield "planCacheClear_missing_query", missing_query, (), {}
    for path in SETTINGS:
        suffix = path.removeprefix("settings.").replace("[].", "_")
        name = "setQuerySettings_" + suffix
        yield name, setting_case, (path,), {}
        if not path.startswith(HINT):
            yield name + "_value", setting_case, (path,), {"value": True}
    yield "setQuerySettings_indexHints", setting_case, ("settings.indexHints",), {}


def histories(*, driver):
    for i, (name, factory, args, kwargs) in enumerate(cases()):
        space = ("opt_c_" if driver else "opt_w_") + str(i)
        plan = factory("shape_type_" + name, space, *args, **kwargs)
        yield monitored(plan, "client.shape_pair") if driver else plan
