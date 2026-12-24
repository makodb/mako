"""Catalog, cache and deployment-dependent pipeline operators."""

from dataclasses import replace

from . import replica, session_store
from .operator_trials import WIRE, Subject, population, reject
from .placement import cursor
from .sessions import LIST_ONLY
from .terms import Contains, Kind, NamespaceIn, Number, Step


def command(db, target, stages, **extra):
    return {"aggregate": target, "pipeline": stages, "cursor": {}, **extra, "$db": db}


def check_pair(m, target, control, result, success, bad, rejection, *, profile="standalone", code=None):
    m.steps.append(Step((*WIRE, success), control, result))
    return replace(reject(m, target, bad, (rejection,), code), profile=profile)


def seed(operator, condition, driver):
    target = Subject("pipeline", operator, condition)
    m = population(target, [{"_id": 1, "n": 3}], driver=driver)
    return m, target, m.database + "." + m.collection


def later(request):
    return {**request, "pipeline": [{"$limit": 1}, *request["pipeline"]]}


def first_option(request, stage):
    return {**request, "pipeline": [stage, *request["pipeline"][1:]]}


def collection(*, driver):
    for name in ("$collStats", "$indexStats"):
        m, target, ns = seed(name, "position", driver)
        if name == "$collStats":
            stage = {name: {"count": {}}}
            row = Contains({"ns": ns, "count": Number(1, True), "host": Kind.NONEMPTY, "localTime": Kind.WALL_TIME},
                           ("shard",))
            rule = "limits.stats_collection"
        else:
            stage = {name: {}}
            counts = Contains({"ops": Kind.NONNEGATIVE, "since": Kind.WALL_TIME})
            row = Contains({"name": "_id_", "key": {"_id": 1}, "host": Kind.NONEMPTY, "accesses": counts},
                           ("shard",))
            rule = "limits.stats_index"
        control = command(m.database, m.collection, [stage])
        yield check_pair(m, target, control, cursor([row], ns), rule, later(control), "limits.stats_position")
    for condition, rule in (("first", "cache.first"), ("hosts", "cache.hosts"), ("concern", "cache.concern")):
        m, target, ns = seed("$planCacheStats", condition, driver)
        stage = {"$planCacheStats": {}}
        control = command(m.database, m.collection, [stage], readConcern={"level": "local"})
        invalid = {
            "first": {"pipeline": [{"$match": {}}, stage]},
            "hosts": {"pipeline": [{"$planCacheStats": {"allHosts": True}}]},
            "concern": {"readConcern": {"level": "majority"}},
        }
        yield check_pair(m, target, control, cursor([], ns), "cache.empty",
                         {**control, **invalid[condition]}, rule)


def diagnostics(*, driver):
    admin = NamespaceIn("admin")
    for condition in ("database", "position"):
        m, target, _ = seed("$currentOp", condition, driver)
        # Match only this active command. No topology-wide count is assumed.
        stages = [{"$currentOp": {"allUsers": True, "idleConnections": False}},
                  {"$match": {"command.comment": m.collection, "op": "command"}}]
        control = command("admin", 1, stages, comment=m.collection)
        row = Contains({"active": True, "op": "command", "command": Contains({"comment": m.collection})})
        bad = later(control) if condition == "position" else {**control, "$db": m.database}
        yield check_pair(m, target, control, cursor([row], admin), "limits.current",
                         bad, "limits.current_context")

    for condition in ("database", "position", "option", "unknown"):
        m, target, _ = seed("$queryStats", condition, driver)
        # Inserting the seed cannot populate a find query shape.
        match = {"key.queryShape.cmdNs.db": m.database, "key.queryShape.cmdNs.coll": m.collection,
                 "key.queryShape.command": "find"}
        control = command("admin", 1, [{"$queryStats": {}}, {"$match": match}])
        errors = {"position": later(control), "database": {**control, "$db": m.database},
                  "option": first_option(control, {"$queryStats": {"transformIdentifiers": {}}}),
                  "unknown": first_option(control, {"$queryStats": {"unknown": True}})}
        rules = {"option": "stats.transform", "unknown": "limits.stats_unknown"}
        yield check_pair(m, target, control, cursor([], admin), "limits.unsampled",
                         errors[condition], rules.get(condition, "stats.placement"))


def inventory(*, driver):
    for condition in ("collection", "position", "unknown"):
        m, target, ns = seed("$listClusterCatalog", condition, driver)
        control = command(m.database, 1, [{"$listClusterCatalog": {}}, {"$match": {"ns": ns}}])
        row = Contains({"ns": ns, "db": m.database, "type": "collection", "sharded": False,
                        "info": Contains({"readOnly": False})}, ("shards", "shardKey"))
        errors = {"position": later(control), "collection": {**control, "aggregate": m.collection},
                  "unknown": first_option(control, {"$listClusterCatalog": {"unknown": True}})}
        rule = "limits.catalog_unknown" if condition == "unknown" else "cluster_catalog.placement"
        yield check_pair(m, target, control, cursor([row], NamespaceIn(m.database)), "limits.catalog",
                         errors[condition], rule, profile="replica")
    for name in ("$listLocalSessions", "$listSessions"):
        for condition in ("position", "user", "db", "array", "flag", "unknown"):
            m, target, _ = seed(name, condition, driver)
            if name == "$listSessions":
                control, namespace = session_store.listing(LIST_ONLY), session_store.NS
            else:
                stages = [{name: {"allUsers": True}}, {"$match": {"_id.id": LIST_ONLY}}]
                control, namespace = command("admin", 1, stages), NamespaceIn("admin")
            invalid = {
                "user": {"users": [{"user": 12, "db": "admin"}]},
                "db": {"users": [{"user": "observer", "db": 12}]},
                "array": {"users": {"user": "observer", "db": "admin"}},
                "flag": {"allUsers": "yes"},
                "unknown": {"unknown": True},
            }
            if condition == "position":
                bad, rule = later(control), "limits.session_position"
            else:
                bad, rule = first_option(control, {name: invalid[condition]}), "limits.session_options"
            yield check_pair(m, target, control, cursor([], namespace), "limits.unused_session",
                             bad, rule, profile="replica")

    m, target, ns = seed("$listSampledQueries", "namespace", driver)
    control = command("admin", 1, [{"$listSampledQueries": {"namespace": ns}}])
    bad = command("admin", 1, [{"$listSampledQueries": {"namespace": 1}}])
    yield check_pair(m, target, control, cursor([], NamespaceIn("admin")), "sampler.empty",
                     bad, "limits.sample_namespace", profile="replica")

    m, target, _ = seed("$querySettings", "option", driver)
    match = {"$match": {"representativeQuery.find": m.collection}}
    control = command("admin", 1, [{"$querySettings": {"showDebugQueryShape": False}}, match])
    bad = command("admin", 1, [{"$querySettings": {"showDebugQueryShape": "false"}}, match])
    yield check_pair(m, target, control, cursor([], NamespaceIn("admin")), "limits.fresh_settings",
                     bad, "limits.debug_type", profile="replica")

    m, target, ns = seed("$shardedDataDistribution", "database", driver)
    control = command("admin", 1, [{"$shardedDataDistribution": {}}, {"$match": {"ns": ns}}])
    yield check_pair(m, target, control, cursor([], NamespaceIn("admin")), "placement.unsharded",
                     {**control, "$db": m.database}, "placement.scope", profile=replica.ROUTER)


def cases(*, driver):
    yield from collection(driver=driver)
    yield from diagnostics(driver=driver)
    yield from inventory(driver=driver)
