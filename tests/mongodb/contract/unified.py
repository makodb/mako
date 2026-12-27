"""An offline index of the pinned driver's Unified Test Format programs.

Project the format onto version, topology, dependencies, nested operations
and assertion kinds. This does not run an upstream test or certify a profile.
"""

from collections import Counter, defaultdict
from itertools import product
import json
import re


FORMAT = "drivers/unified-test-format/"
TOPOLOGIES = ("single", "replicaset", "sharded", "load-balanced")
BASE = (8, 0, 0)
AFTER = (8, 1, 0)
PROFILE = "single", "replicaset", "sharded"
GUARDS = {"minServerVersion", "maxServerVersion", "serverless", "topologies",
          "auth", "authMechanism", "csfle", "serverParameters", "dsc"}


def version(text):
    if type(text) is not str or not re.fullmatch(r"[0-9]+(?:\.[0-9]+){0,2}", text):
        raise ValueError("invalid unified version string")
    parts = tuple(map(int, text.split(".")))
    return parts + (0,) * (3 - len(parts))


def project_requirement(req):
    if type(req) is not dict or set(req) - GUARDS:
        raise ValueError("unknown unified requirement")
    lower = version(req.get("minServerVersion", "0"))
    upper = version(req["maxServerVersion"]) if "maxServerVersion" in req else None
    if upper is not None and lower > upper:
        raise ValueError("reversed unified server range")
    if BASE < lower < AFTER or upper is not None and BASE <= upper < AFTER:
        raise ValueError("8.0 patch-specific requirement needs a split profile")
    applicable = lower <= BASE and (upper is None or BASE <= upper)
    allowed = req.get("topologies", list(TOPOLOGIES))
    if (type(allowed) is not list or not allowed or any(type(name) is not str for name in allowed)
            or set(allowed) - {*TOPOLOGIES, "sharded-replicaset"}):
        raise ValueError("unknown unified topology")
    if ("auth" in req and type(req["auth"]) is not bool or
            "authMechanism" in req and type(req["authMechanism"]) is not str or
            "csfle" in req and type(req["csfle"]) not in (bool, dict) or
            "serverParameters" in req and type(req["serverParameters"]) is not dict):
        raise ValueError("malformed unified dependency")
    csfle = req.get("csfle")
    if type(csfle) is dict:
        if set(csfle) != {"minLibmongocryptVersion"}:
            raise ValueError("unknown unified CSFLE requirement")
        version(csfle["minLibmongocryptVersion"])
    if "serverParameters" in req and not req["serverParameters"]:
        raise ValueError("empty unified server parameters")
    # MongoDB 8.0 shards all use replica sets.
    topologies = {"sharded" if k == "sharded-replicaset" else k for k in allowed}
    for name in ("serverless", "dsc"):
        if req.get(name, "allow") not in ("allow", "forbid", "require"):
            raise ValueError("unknown unified deployment flag")
    conditional = (req.get("serverless") == "require" or req.get("dsc") == "require" or
                   bool(req.get("auth")) or "authMechanism" in req or "serverParameters" in req or
                   ("csfle" in req and req["csfle"] is not False))
    return applicable, topologies, conditional


def eligible(file, test):
    """OR within each scope, AND across scopes. Retain conditional branches."""
    groups = []
    for item in file, test:
        options = item.get("runOnRequirements", [{}])
        if type(options) is not list or not options or ("runOnRequirements" in item and not all(options)):
            raise ValueError("malformed unified requirements")
        groups.append([project_requirement(o) for o in options])
    supported, ordinary = set(), set()
    version_ok = False
    for (file_ok, outer, a), (case_ok, inner, b) in product(*groups):
        if file_ok and case_ok:
            version_ok = True
            supported.update(outer & inner)
            if not a and not b:
                ordinary.update(outer.intersection(inner, PROFILE))
    if "skipReason" in test:
        status = "skip"
    elif not version_ok:
        status = "other-version"
    elif not supported:
        status = "no-common-topology"
    elif ordinary:
        status = "candidate"
    else:
        status = "conditional"
    return {"gate": status, "topologies": sorted(supported), "ordinary": sorted(ordinary)}


def shape(item, schema, name):
    if type(item) is not dict or set(schema.get("required", [])) - item.keys():
        raise ValueError(f"incomplete unified {name}")
    if schema.get("additionalProperties") is not False or item.keys() - schema["properties"].keys():
        raise ValueError(f"unreviewed unified {name} field")


def operation_paths(items, schema, base="/operations"):
    def walk(op, path):
        shape(op, schema, "operation")
        for constraint in schema["allOf"]:
            if all(key in op for key in constraint["not"]["required"]):
                raise ValueError("conflicting unified outcome directives")
        if "ignoreResultAndError" in op and type(op["ignoreResultAndError"]) is not bool:
            raise ValueError("invalid unified outcome suppression")
        yield path, op
        args = op.get("arguments", {})
        if type(args) is not dict:
            raise ValueError("invalid unified arguments")
        if op["name"] == "runOnThread":
            yield from walk(args["operation"], path + "/arguments/operation")
        elif op["name"] == "withTransaction":
            yield from operation_paths(args["callback"], schema, path + "/arguments/callback")
        elif {"operations", "operation", "callback"}.intersection(args):
            raise ValueError("unreviewed nested operation")
    for i, op in enumerate(items):
        yield from walk(op, f"{base}/{i}")


def operations(items, schema):
    for _, op in operation_paths(items, schema):
        yield op


def locations(text, tests):
    """Find exact source lines even for minified or re-indented JSON."""
    match, = re.finditer(r'"tests"\s*:\s*\[', text)
    start = match.end()
    decoder = json.JSONDecoder()
    line = text.count("\n", 0, start) + 1
    for test in tests:
        index = re.compile(r"[\s,]*").match(text, start).end()
        parsed, end = decoder.raw_decode(text, index)
        if parsed != test:
            raise ValueError("unified test source position changed")
        line += text.count("\n", start, index)
        first = line
        line += text.count("\n", index, end)
        yield [first, line]
        start = end


def assertions(test, ops):
    counts = Counter()
    for op in ops:
        if op.get("ignoreResultAndError"):
            counts["ignored"] += 1
        elif "expectError" in op:
            counts["error"] += 1
        elif "expectResult" in op:
            counts["result"] += 1
        else:
            counts["success"] += 1
    if "expectEvents" in test:
        counts["eventGroups"] = len(test["expectEvents"])
        counts["events"] = sum(len(group["events"]) for group in test["expectEvents"])
    for key in ("expectLogMessages", "expectTracingMessages", "outcome"):
        if key in test:
            counts[key] = len(test[key])
    if "expectLogMessages" in test:
        counts["messages"] = sum(len(group["messages"]) for group in test["expectLogMessages"])
    return dict(counts)


def example_path(name):
    return (name if "/" in name else "crud/unified/" + name) + ".json"


def extract(root, docs, examples, *, sites=None):
    import unified_entities
    import helper_links
    helpers = dict(helper_links.registered())
    import published_pool_events
    controls = published_pool_events.installed()
    import native_links
    import obligations
    import pool_links
    observers = pool_links.registered()
    schema = json.loads(docs[FORMAT + "schema-1.30.json"])
    if not all(k in docs[FORMAT + "unified-test-format.md"] for k in
               ("#### runOnRequirement", "### Version String", "test.skipReason")):
        raise ValueError("unified test format sections changed")
    fields = schema["definitions"]
    if set(fields["runOnRequirement"]["properties"]) != GUARDS:
        raise ValueError("changed unified requirements")
    audits = {}
    for row in examples:
        key = example_path(row["suite"]), row["testIndex"]
        if key in audits:
            raise ValueError("duplicate driver example audit")
        audits[key] = row
    tests = root / "src/libmongoc/tests/json"
    for path in sorted(tests.rglob("*.json")):
        text = path.read_text()
        data = json.loads(text)
        if type(data) is not dict or not {"schemaVersion", "tests"}.issubset(data):
            continue
        shape(data, schema, "file")
        if not (1, 0, 0) <= version(data["schemaVersion"]) < (1, 31, 0):
            raise ValueError("unknown unified schema version")
        suite = path.relative_to(tests).as_posix()
        indexes = locations(text, data["tests"])
        for i, (test, lines) in enumerate(zip(data["tests"], indexes, strict=True)):
            shape(test, fields["test"], "test")
            located = list(operation_paths(test["operations"], fields["operation"]))
            ops = [op for _, op in located]
            row = {"suite": suite, "testIndex": i, "lines": lines, **eligible(data, test)}
            row.update(unified_entities.inspect(data, test, located, fields))
            for key, doc in (("fileRequirements", data), ("testRequirements", test)):
                if "runOnRequirements" in doc:
                    row[key] = doc["runOnRequirements"]
            row["operations"] = [op["name"] for op in ops]
            row["expectations"] = assertions(test, ops)
            audit = audits.pop((suite, i), None)
            if audit is not None:
                if audit["status"] == "other-version":
                    if row["gate"] != "other-version":
                        raise ValueError("driver audit version mismatch")
                elif audit["status"] != "checked" or row["gate"] not in ("conditional", "candidate"):
                    raise ValueError("driver audit profile mismatch")
                else:
                    row["checked"] = audit["assertions"]
                    if "history" in audit:
                        row["history"] = audit["history"]
                        if suite.startswith("crud/"):
                            from published_crud import observer
                            observer(data, test)
            observer = observers.pop((suite, i), None)
            if observer is not None:
                row["poolObserver"], _ = pool_links.describe(observer, row, data)
            native_links.extract(row, data)
            helper = helpers.pop((row["suite"], i), None)
            if helper is not None:
                row["publicHelper"], _ = helper_links.describe(row, helper, data)
            controlled = controls.pop((row["suite"], i), None)
            if controlled is not None:
                row["poolFault"] = published_pool_events.installation(row, controlled, data)
            if sites is not None:
                sites.append(obligations.extract(row, test, located))
            yield row
    if helpers:
        raise ValueError("public helpers without a source case")
    if controls:
        raise ValueError("pool controls without a source case")
    if audits:
        raise ValueError("driver examples missing from unified inventory")


def validate_links(rows, deployed, peers, guards=None):
    """A published case can point only to a real plan on an admitted profile."""
    import published_auth_retries
    import published_auth_monitor
    import published_balance
    import published_balanced_logs
    import published_vault
    import published_explicit
    import published_vault_writes
    import published_oidc
    import published_queryable
    import helper_links
    import native_links
    import pool_links
    observers = pool_links.registered()
    native = native_links.registered()
    native.update(native_links.routers())
    native.update(native_links.discovery())
    import published_pool_events
    controls = published_pool_events.installed()
    ordinary = {"standalone": "single", "historical-series": "single",
                "replica": "replicaset", "session-store": "replicaset", "two-routers": "sharded"}
    pending = dict(guards or {})
    for row in rows:
        observer = observers.get((row.get("suite"), row.get("testIndex")))
        pool_links.validate(row, observer, deployed, peers)
        helper_links.validate(row, deployed, peers)
        native_links.validate(row, native.get((row.get("suite"), row.get("testIndex"))), deployed, peers)
        controlled = controls.get((row.get("suite"), row.get("testIndex")))
        if controlled is not None:
            if (row.get("poolFault") != published_pool_events.installation(row, controlled)
                    or deployed.get(controlled.name) != controlled.profile or controlled.name in peers):
                raise ValueError("missing private pool installation")
        elif "poolFault" in row:
            raise ValueError("unregistered pool installation")
        if "history" not in row:
            continue
        name = row["history"]
        if not row.get("checked") or row["gate"] not in ("candidate", "conditional"):
            raise ValueError(f"unaudited unified case for {name}")
        if (name in peers) == (name in deployed):
            raise ValueError(f"missing or ambiguous unified history {name}")
        if row["gate"] == "conditional":
            if published_auth_monitor.selected(row):
                plan = published_auth_monitor.linked(row)
                if deployed.get(name) != plan.profile or name in peers:
                    raise ValueError("authenticated monitoring requires private standalone")
                continue
            if row["suite"] in published_balance.FILES:
                plan = published_balance.linked(row)
                if deployed.get(name) != plan.profile or name in peers:
                    raise ValueError("load balanced pool requires the private routers")
                continue
            if published_balanced_logs.selected(row):
                plan = published_balanced_logs.linked(row)
                if deployed.get(name) != plan.profile or name in peers:
                    raise ValueError("load balanced logging requires the private routers")
                continue
            if published_queryable.selected(row):
                if (published_queryable.linked(row) != name or name in peers
                        or deployed.get(name) != published_queryable.q.PROFILE):
                    raise ValueError("queryable encryption requires a private replica")
                continue
            if published_oidc.selected(row):
                plan = published_oidc.linked(row)
                if deployed.get(name) != plan.profile or name in peers:
                    raise ValueError("OIDC requires the private handshake and command server")
                continue
            if published_vault_writes.selected(row):
                if (published_vault_writes.linked(row) != name or name in peers
                        or deployed.get(name) != published_vault_writes.profile(row)):
                    raise ValueError("unregistered key vault write profile")
                continue
            if row["suite"] in published_vault.FILES or published_explicit.selected(row):
                module = published_vault if row["suite"] in published_vault.FILES else published_explicit
                if (module.linked(row) != name or deployed.get(name) != published_vault.vault.PROFILE
                        or name in peers):
                    raise ValueError("explicit encryption requires the key vault deployment")
                continue
            if row["suite"] in published_auth_retries.SUITES:
                plan = published_auth_retries.linked(row)
                if deployed.get(name) != plan.profile or name in peers:
                    raise ValueError("authenticated case requires the private replica")
                continue
            requirements = row.get("fileRequirements", [])
            if (name not in peers or len(requirements) != 1 or name not in pending
                    or pending.pop(name) != (row["suite"], row["testIndex"], requirements[0].get("serverParameters"))):
                raise ValueError(f"unreviewed conditional peer {name}")
        if (row.get("suite", "").startswith("server_discovery_and_monitoring/unified/")
                and row["suite"].endswith("-emit-topology-changed-before-close.json")):
            expected = {"standalone": ("standalone", "single"), "sharded": ("two-routers", "sharded"),
                        "replicaset": ("voters", "replicaset")}
            profile = expected.get(row["suite"].split("/")[-1].split("-")[0])
            if profile is None or deployed.get(name) != profile[0] or row["ordinary"] != [profile[1]]:
                raise ValueError(f"invalid topology lifecycle for {name}")
        elif row.get("suite") == "server_discovery_and_monitoring/unified/rediscover-quickly-after-step-down.json":
            if deployed.get(name) != "voters" or row["ordinary"] != ["replicaset"]:
                raise ValueError(f"invalid primary change profile for {name}")
        elif row.get("suite", "").startswith("server_discovery_and_monitoring/unified/logging-") and name in deployed:
            expected = {"standalone.json": ("standalone", "single"), "replicaset.json": ("voters", "replicaset"),
                        "sharded.json": ("two-routers" if row["testIndex"] == 0 else "router", "sharded")}
            profile = expected.get(row["suite"].split("-")[-1])
            if profile is None or deployed[name] != profile[0] or row["ordinary"] != [profile[1]]:
                raise ValueError(f"invalid topology log profile for {name}")
        elif row.get("suite", "").startswith("server_selection/logging/") and name in deployed:
            expected = {"standalone.json": ("standalone", "single"), "operation-id.json": ("standalone", "single"),
                        "sharded.json": ("router", "sharded"), "replica-set.json": ("voters", "replicaset")}
            profile = expected.get(row["suite"].split("/")[-1])
            if profile is None or deployed[name] != profile[0] or row["ordinary"] != [profile[1]]:
                raise ValueError(f"invalid selection profile for {name}")
        elif (row.get("suite"), row.get("testIndex")) == (
                "change_streams/unified/change-streams-showExpandedEvents.json", 8):
            if deployed.get(name) != "router" or row["ordinary"] != ["sharded"]:
                raise ValueError(f"invalid unified profile for {name}")
        elif name in deployed and ordinary.get(deployed[name]) not in row["ordinary"]:
            raise ValueError(f"invalid unified profile for {name}")
    if pending:
        raise ValueError("conditional peer without a published source")


def summarize(suites, rows):
    expected = {(s["suite"], n) for s in suites for n in range(s["tests"])}
    groups = defaultdict(Counter)
    for row in rows:
        key = row["suite"], row["testIndex"]
        if key not in expected:
            raise ValueError("unexpected or duplicate unified case")
        expected.remove(key)
        group = groups[row["suite"].split("/")[0]]
        group[row["gate"]] += 1
        group["total"] += 1
        group["operations"] += len(row["operations"])
        group["entities"] += row["entityCount"]
        group["entityMatches"] += row.get("entityMatches", 0)
        group["receiverDifferences"] += len(row.get("receiverDifferences", []))
        if "runnerSkipLine" in row:
            group["runnerSkip"] += 1
        if row.get("checked"):
            group["checked"] += 1
        if "history" in row:
            group["linked"] += 1
    if expected:
        raise ValueError("missing unified cases")
    total = Counter()
    for group in groups.values():
        total.update(group)
    return {"total": dict(total), "groups": {k: dict(v) for k, v in sorted(groups.items())}}


def lookup(selector, rows, source):
    suite, sep, raw = selector.partition("#")
    if sep and not re.fullmatch("0|[1-9][0-9]*", raw):
        raise ValueError("expected a zero-based test index")
    matches = [r for r in rows if r["suite"] == suite and (not sep or str(r["testIndex"]) == raw)]
    if not matches:
        raise ValueError("unknown unified suite or index")
    base = "https://github.com/{repository}/blob/{revision}/src/libmongoc/tests/".format(**source)
    result = []
    for r in matches:
        item = {**r, "source": f"{base}json/{suite}#L{r['lines'][0]}-L{r['lines'][1]}"}
        if "runnerSkipLine" in r:
            item["runnerSkipSource"] = f"{base}unified/runner.c#L{r['runnerSkipLine']}"
        result.append(item)
    return result
