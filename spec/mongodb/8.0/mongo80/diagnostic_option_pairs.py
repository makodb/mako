"""Diagnostic option types, readbacks and counterexamples on isolated catalog data."""

from dataclasses import replace

from . import diagnostics, explain, inspection, maintenance, metadata, profiling, statistics
from .client import ComparedCall
from .database_hash import DatabaseHash
from .histories import read_all
from .model import Model
from .operator_trials import WIRE, failure
from .option_pairs import monitored, rejection
from .range_size import RangeSize
from .terms import Contains, History, Kind, Ref, SourceReview, Step, ok, require


SUITE = "diagnostic-option-types"
SCOPE = {
    "collStats": ("scale",),
    "dbStats": ("scale", "freeStorage"),
    "dbHash": ("collections", "maxTimeMS"),
    "dataSize": ("estimate", "min", "max", "keyPattern"),
    "connectionStatus": ("showPrivileges",),
    "validate": tuple(sorted(inspection.MODES)),
    "validateDBMetadata": ("apiParameters", "db", "collection"),
    "explain": ("verbosity",),
    "compact": ("dryRun", "force", "freeSpaceTargetMB"),
    "profile": ("sampleRate", "slowms", "filter"),
}


def binary_probe(good, path):
    """Test a separate interpretation without reading any prior binding."""
    if good.command == "dbHash" and path == "collections":
        names = ("base", "other")
        reply = ok(host=Kind.NONEMPTY, collections=dict.fromkeys(names, Kind.CHECKSUM),
                   uuids=dict.fromkeys(names, Kind.UUID), capped=[], timeMillis=Kind.NONNEGATIVE_NUMBER,
                   md5=Kind.CHECKSUM)
        return SourceReview("option.hash_binary_scope", reply)
    if good.command == "validate" and path in ("full", "repair", "metadata", "checkBSONConformance"):
        require(good.request[path] is True, "enabled validation control")
        reply = good.expect
        if "uuid" in reply.fields:
            reply = replace(reply, fields={**reply.fields, "uuid": Kind.UUID})
        return SourceReview("option.validate_binary_flag", reply)
    return None


def contrast(steps, command, path, *, index=None):
    good = steps[-1]
    require(good.command == command and good.review is None, "single diagnostic control")
    rule = "option.diagnostic_type"
    bad = rejection(WIRE, good.request, path, rule)
    steps.insert(-1 if index is None else index, replace(bad, review=binary_probe(good, path)))


def sizes(name, command, path):
    if command == "dataSize":
        r = RangeSize(name)
        m = r.model
        r.measure("_id", 1, 3, path == "estimate")
    else:
        m = statistics.populate(name)
        if command == "dbStats":
            statistics.database(m, scale=4.75, free=1)
        else:
            statistics.collection(m, scale=4.75)
    contrast(m.steps, command, path)
    read_all(m)
    return m.finish()


def hashes(name, path):
    catalog = DatabaseHash("catalog_option_hash_" + name)
    # Bind before the rejection so a later comparison never depends
    # on a digest from a failed position.
    catalog.measure(["base"])
    catalog.measure(["base", "missing"], max_time=30000)
    contrast(catalog.steps, "dbHash", path)
    catalog.measure(["base"])
    return History(name, tuple(catalog.steps))


def health(name, path):
    m = inspection.setup(name)
    # The separate enabled background profile has a release-specific
    # availability check. Use a foreground control on this standalone.
    flags = {path: path != "background"}
    inspection.examine(m, flags)
    contrast(m.steps, "validate", path)
    inspection.identity(m, Ref)
    return inspection.finish(m)


def metadata_scope(name, path):
    database = "catalog_diagnostic_" + name
    catalogs, steps = {}, []
    for db, coll in ((database, "base"), (database, "other"), (database + "_b", "base")):
        m = Model("metadata", coll, db)
        m.issue({"insert": coll, "documents": [{"_id": 1, "item": "sample", "price": 7}]})
        m.issue({"createIndexes": coll, "indexes": [metadata.TEXT]})
        catalogs[db, coll] = m.state.catalog
        steps.extend(m.steps)
    steps.append(metadata.check_metadata(catalogs, database, "base"))
    contrast(steps, "validateDBMetadata", path)
    steps.append(metadata.check_metadata(catalogs, database))
    steps.append(metadata.check_metadata(catalogs, None, "base"))
    steps.append(metadata.check_metadata(catalogs, database, "base", strict=False))
    return History(name, tuple(steps))


def connection(name):
    def status(enabled):
        return diagnostics.diagnostic({"connectionStatus": 1, "showPrivileges": enabled})

    steps = [status(False), status(True)]
    contrast(steps, "connectionStatus", "showPrivileges")
    return History(name, (*steps, status(False)))


def explain_write(name):
    m = explain.seeded(name)
    # The explained update would modify real rows if executed.
    control = explain.explain(m, next(explain.writes(m.collection)), "executionStats", comment="write")
    m.steps.append(control)
    contrast(m.steps, "explain", "verbosity")
    m.steps.insert(-1, Step((*WIRE, "option.explain_value"), {**control.request, "verbosity": "unknown"},
                            failure(None)))
    read_all(m)
    return m.finish()


def compact(name, path):
    m = maintenance.indexed(name)
    index = len(m.steps)
    maintenance.observe(m, constraint=False)
    maintenance.compact(m, dryRun=True, force=False, freeSpaceTargetMB=20, comment={"mode": "estimate"})
    contrast(m.steps, "compact", path, index=index)
    maintenance.observe(m, constraint=False)
    return m.finish()


def profiler(name, path):
    p = profiling.Profiler(name)
    p.configure(-1)
    p.configure(-1)
    if path == "filter":
        p.configure(1, filter={"op": "query"})
        p.steps.insert(1, rejection(WIRE, p.steps[-1].request, path, "option.diagnostic_type"))
    else:
        p.configure(1, **{path: 0.25 if path == "sampleRate" else 450})
        contrast(p.steps, "profile", path, index=1)
    if path == "sampleRate":
        command = p.steps[-1].request
        p.steps.insert(2, Step((*WIRE, "option.profile_rate"), {**command, path: 1.5}, failure(None)))
    p.configure(-1)
    p.configure(-1, db=profiling.OTHER)
    if path == "filter":
        p.configure(0, filter="unset")
    else:
        p.configure(0, slowms=100, sampleRate=1.0)
    p.configure(-1)
    return p.finish()


def client(plan):
    result = monitored(plan, "client.diagnostic_pair")
    calls = []
    for step, call in zip(plan.steps, result.steps, strict=True):
        if step.review and step.review.rule == "profile.note":
            public = Contains({"success": True, "reply": step.review.expect}, ("error",))
            call = replace(call, rules=(*call.rules, "client.profile_result"))
            call = ComparedCall.alongside(call, "client.profiling", public)
        elif step.review:
            key = {"option.validate_binary_flag": "client.validate_binary_flag",
                   "option.hash_binary_scope": "client.hash_binary_scope"}[step.review.rule]
            public = Contains({"success": True, "reply": step.review.expect,
                               "events": call.expect.fields["events"]}, ("error",))
            call = ComparedCall.alongside(call, key, public)
        calls.append(call)
    return replace(result, steps=tuple(calls))


def independent(plan, index):
    # No failed setup or UUID binding may be used in later observations.
    command = plan.name.removeprefix("driver-").removeprefix("diagnostic_type_").split("_")[0]
    return index > {"validate": 3, "validateDBMetadata": 6, "dbHash": 5, "compact": 3}.get(command, 1)


def histories(*, driver):
    for i, (command, fields) in enumerate(SCOPE.items()):
        for j, path in enumerate(fields):
            name = ("opt_c_" if driver else "opt_w_") + str(i) + "_" + str(j)
            if command in ("dbStats", "collStats", "dataSize"):
                h = sizes(name, command, path)
            elif command == "connectionStatus":
                h = connection(name)
            elif command == "explain":
                h = explain_write(name)
            else:
                factory = {"validate": health, "validateDBMetadata": metadata_scope, "dbHash": hashes,
                           "compact": compact, "profile": profiler}[command]
                h = factory(name, path)
            plan = replace(h, name="diagnostic_type_" + command + "_" + path)
            yield client(plan) if driver else plan
