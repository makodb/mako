"""MongoDB 8.0 core V1. Define obligations before looking at any observations."""

from collections import Counter, defaultdict
import json
from pathlib import Path
import re
import unittest

import contract
import contract_export
import ledger
import operator_usage
import sources
from mongo80 import fields, replica, server_faults
from mongo80.client import PublishedCall

ROOT = sources.SPEC / "v1"
AREAS = ("exchange", "semantics", "recovery")
COMMANDS = """
hello ping buildInfo connectionStatus
listDatabases listCollections create collMod renameCollection drop dropDatabase
insert update delete findAndModify bulkWrite
find getMore killCursors count distinct aggregate explain
createIndexes listIndexes dropIndexes
startSession refreshSessions endSessions killSessions commitTransaction abortTransaction
""".split()
PROFILES = {"standalone", "replica", "secure", "auth-standalone", "secure-replica",
            "session-store", "test-replica"}
INIT = {*replica.SETUPS.values(), server_faults.INIT}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def read(path):
    from reference_report import unique
    return json.loads(path.read_bytes(), object_pairs_hook=unique)


def obligations():
    items = {}
    for area in AREAS:
        for item in read(ROOT / f"{area}.json"):
            key = item["id"]
            require(set(item) == {"id", "commands", "behavior", "rules", "histories"}
                    and re.fullmatch(area + r"\.[a-z0-9_-]+", key) and key not in items
                    and type(item["behavior"]) is str and item["behavior"].strip(), f"invalid obligation {key}")
            for attr in ("commands", "rules", "histories"):
                values = item[attr]
                require(type(values) is list and values and all(type(v) is str and v for v in values)
                        and len(values) == len(set(values)), f"invalid {attr} in {key}")
            items[key] = item
    names = {name for b in items.values() for name in b["commands"]}
    require(names == set(COMMANDS), f"V1 command drift {sorted(names ^ set(COMMANDS))}")
    return items


def primary(step):
    return [k for k in step.rules if type(step) is not PublishedCall or k != step.example_rule]


def checks(step):
    if review := getattr(step, "review", None):
        yield review.rule
    if type(step) is PublishedCall:
        yield step.example_rule


def resolve(items, plans):
    """Use existing histories in contract order. An entire named history is mandatory."""
    wanted = {n for b in items.values() for n in b["histories"]}
    require(not wanted.intersection(INIT), "deployment setup is not a behavior")
    selected = {}
    for plan in plans:
        if plan.name in wanted:
            require(plan.name not in selected and plan.profile in PROFILES and plan.steps,
                    f"invalid V1 plan {plan.name} on {plan.profile}")
            selected[plan.name] = plan
    missing = sorted(wanted - selected.keys())
    require(not missing, f"missing V1 histories {missing}")
    witnesses = {name: {k for s in p.steps for k in primary(s)} for name, p in selected.items()}
    for key, b in items.items():
        absent = set(b["rules"]).difference(*(witnesses[n] for n in b["histories"]))
        require(not absent, f"{key} has no primary step for {sorted(absent)}")
    return list(selected.values())


def select(suites):
    return resolve(obligations(), (p for suite in ("all", "server-faults", "driver-helpers", "failpoints")
                                   for p in suites[suite]))


def exchanges(step):
    # The SCRAM reconnect observer returns authentication decisions directly.
    # It has no APM event sequence to mine for command options or operators.
    if "api" in step.request and "events" not in getattr(step.expect, "fields", {}):
        return
    yield from operator_usage.commands(step)


def named_commands(step):
    if step.command:
        yield step.command
    if "api" in step.request:
        for name, _, kind in exchanges(step):
            if kind == "requiredC":
                yield name


def locations(plans):
    steps = {}
    for p in plans:
        rows = []
        for s in p.steps:
            row = {"require": primary(s)}
            if s.command:
                row["command"] = s.command
            if "api" in s.request:
                row["call"] = s.request["api"]
            if other := list(checks(s)):
                row["compare"] = other
            rows.append(row)
        steps[p.name] = {"profile": p.profile, "steps": rows}
    return steps


def catalog(plans):
    """Classify public inputs at their source rows. Occurrence only binds that form."""
    import assertion_evidence
    commands = {r["command"]: r for r in sources.rows("commands")}
    declared = set(COMMANDS)
    require(declared <= commands.keys() and not any(commands[c]["removed"] for c in declared),
            "missing active command page")
    extra = {s.command for p in plans for s in p.steps if s.command} - declared
    groups = defaultdict(list)
    for name, row in commands.items():
        kind = ("required" if name in declared else "optionalGridFS" if name == "filemd5"
                else "removed" if row["removed"] else "fixtureOnly" if name in extra else "outsideWorkflow")
        groups[kind].append(name)

    # The command tables include result fields. Only input arguments and
    # options are candidates. Keep the no-table syntax inventory alongside them.
    _, manual = ledger.options([])
    raw = defaultdict(list)
    operators = defaultdict(lambda: defaultdict(list))
    forms = operator_usage.sources_by_role()
    parsers = defaultdict(list)
    for p in plans:
        for i, s in enumerate(p.steps, 1):
            site = f"{p.name}#{i}"
            if "api" in s.request:
                parser = s.request["api"].removeprefix("mongoc_collection_")
                for key in s.request.get("opts", {}):
                    parsers[parser, key].append(site)
            elif s.command in declared:
                raw[s.command].append((s.request, site))
            for name, body, channel in exchanges(s):
                if name in declared and channel != "optionalC":
                    for key in set(operator_usage.command(name, body)) & forms.keys():
                        operators[key][channel].append(site)
    inputs = {}
    for name, row in manual.items():
        cells = [f for f in row["fields"] if f["role"] in ("argument", "option")]
        syntax = row.get("syntax", {})
        paths = {}
        for slot in (*cells, *syntax.get("inputs", []), *syntax.get("alternate", [])):
            path = slot["path"]
            paths.setdefault(path, []).append(slot["line"])
        if paths:
            inputs[name] = {k: {"lines": lines, "raw": [site for doc, site in raw[name]
                                                         if list(fields.values(doc, k))]}
                            for k, lines in sorted(paths.items())}
    opts = {x["parser"]: {k: parsers[x["parser"], k] for k in x["recognizedKeys"]}
            for x in sources.rows("options")}
    roles = {f"{r} {symbol}": dict(operators[r, symbol]) for r, symbol in sorted(forms)}
    used = {k for p in plans for s in p.steps for k in primary(s)}
    # A requirement group can mention several obligations. Only intersections
    # are in scope, never the rest of the paragraph or the entire driver suite.
    drivers = {path: [sorted(set(g["rules"]) & used) for g in rows]
               for path, rows in read(sources.SPEC / "driver-review.json").items()}
    names = {p.name for p in plans}
    assertions, counts = {}, Counter()
    cases, _ = assertion_evidence.prepare(*(sources.rows(k) for k in ("unified", "assertions", "conditional")))
    for (suite, number), (_, rows, _, _) in cases.items():
        for site, _, name in rows:
            if name in names:
                assertions[f"{suite}#{number}{site['path']}"] = name
                counts["selected"] += 1
            else:
                counts["unselected" if name else site["status"]] += 1
    return {"commands": dict(groups), "manualInputs": inputs, "collectionOptions": opts,
            "operatorRoles": roles, "driverReview": drivers, "assertionLinks": assertions,
            "assertions": dict(counts)}


def schedule(plans):
    import run
    profiles = defaultdict(Counter)
    for profile, group in run.deployments(plans):
        for p in group:
            row = profiles[profile]
            row["histories"] += 1
            row["steps"] += len(p.steps)
            row["calls"] += sum("api" in s.request for s in p.steps)
            row["setups"] += int(p.name in INIT)
    return dict(profiles)


def register(plans):
    items = obligations()
    names = {n for b in items.values() for n in b["histories"]}
    bodies = {p.name: p for p in plans if p.name in names}
    require(names == bodies.keys() and all(p.name in names | INIT for p in plans), "incorrect prerequisites")
    registry = contract.rulebook()
    index = {}
    for key, item in items.items():
        selected = [bodies[n] for n in item["histories"]]
        commands = {name for p in selected for s in p.steps for name in named_commands(s)}
        require(set(item["commands"]) <= commands,
                f"{key} missing command or call {sorted(set(item['commands']) - commands)}")
        index[key] = sorted({p.profile for p in selected})
    required = {k for p in bodies.values() for s in p.steps for k in primary(s)}
    other = {k for p in bodies.values() for s in p.steps for k in checks(s)}
    require(all(registry[k]["evidence"] for k in required | other), "unsourced rule")
    require(not required.intersection(other), "a comparison is also required")
    manifest = contract_export.verify((None, p, ()) for p in plans)
    return {"version": 2, "requiredProfiles": index,
            "behaviorCounts": {a: sum(k.startswith(a + ".") for k in index) for a in AREAS},
            "primaryRules": len(required), "comparisons": sorted(other),
            "schedule": schedule(plans), "setup": sorted(set(manifest) - names),
            "historySHA256": manifest, "selection": locations(plans), "inventory": catalog(bodies.values())}


def encoded(index):
    # Keep one row per named history, source page or requirement group.
    def render(obj, depth):
        if depth == 0 or type(obj) is not dict or not obj:
            return json.dumps(obj, sort_keys=True, separators=(",", ":"))
        return "{\n" + ",\n".join(json.dumps(k) + ":" + render(obj[k], depth - 1)
                                   for k in sorted(obj)) + "\n}"
    return (render(index, 3) + "\n").encode()


def verify_index(plans):
    index = register(plans)
    require((ROOT / "register.json").read_bytes() == encoded(index), "stale V1 register")
    decisions(index, contract.rulebook())
    return index


def decisions(index, registry):
    rows = read(ROOT / "decisions.json")
    require(set(rows) == set(index["comparisons"]), "missing or stale V1 decision")
    for key, entry in rows.items():
        require(set(entry) == {"controls", "basis"} and entry["basis"].strip()
                and registry[key].get("publishedAgainst") == entry["controls"],
                f"unanchored V1 interpretation {key}")
    for history in index["selection"].values():
        for step in history["steps"]:
            for key in step.get("compare", []):
                require(rows[key]["controls"] in step["require"], f"missing primary for {key}")


def clean(report, comparisons, *, skipped=()):
    """Never substitute a supplemental verdict for a missing primary observation."""
    require(report["wholeSuite"] is True and report["inapplicable"] == list(skipped)
            and not report["failures"] and not report["blocked"] and not report["sourceReviews"]
            and not report["mandatoryReviews"] and report["passedSteps"] == report["steps"]
            and report["passedHistories"] == report["histories"], "incomplete V1 evidence")
    require(set(comparisons) == {r["rule"] for k in ("publishedChecks", "publishedExamples")
                                 for r in report[k]}, "missing comparison results")
    require(all(r["matched"] is True for r in report["publishedExamples"]), "unmatched literal example")


def publish(path, plans, index):
    import reference_report
    import rule_evidence
    import targets
    report = read(path)
    version, harness = contract.contract_id(), contract.harness_id()
    require((report["specSHA256"], report["harnessSHA256"]) == (version, harness), "stale V1 report")
    manifest = contract_export.parse((sources.SPEC / "histories.sha256").read_text())
    tests = unittest.defaultTestLoader.discover(str(sources.HOME))
    require(report["offlineChecks"]["tests"] == tests.countTestCases()
            and report["offlineChecks"]["modules"] == sum(bool(m.countTestCases()) for m in tests),
            "incomplete offline checks")
    require(report["binarySHA256"] == targets.binary_id(targets.mongodb_binary(True))
            and reference_report.SHA.fullmatch(report["driverSHA256"]), "wrong or missing binary")
    credits = rule_evidence.Credits()
    result = reference_report.audit_one(("mongodb", "core-v1"), plans, report,
                                        contract.rulebook(), manifest, credits=credits)
    clean(report, index["comparisons"])
    observers = [{k: x[k] for k in ("version", "sha256")} for x in sources.ORIGINS["poolObserver"]]
    require(report.get("poolObserver") == observers, "missing observer identity")
    supplemental = defaultdict(Counter)
    for entry in report["publishedChecks"]:
        supplemental[entry["rule"]]["checked"] += 1
        supplemental[entry["rule"]]["matched"] += int(entry["matched"])
    # Every receipt in the selected schedule is accounted for above.
    # Credit a behavior only after that universal check, including its setup.
    require((version, harness) == (contract.contract_id(), contract.harness_id()), "changed during review")
    files = ("sources.sha256", "origins.json", "inventory.sha256", "histories.sha256",
             "v1/register.json", "v1/decisions.json")
    return {"specSHA256": version, "harnessSHA256": harness, "reportSHA256": sources.digest(path.read_bytes()),
            "inputs": {k: sources.digest((sources.SPEC / k).read_bytes()) for k in files},
            "server": read(sources.HOME.parent / "reference.json")["mongodb"]["version"],
            "mongodbSHA256": report["binarySHA256"], "libmongoc": report["driverRuntime"],
            "adapterSHA256": report["driverSHA256"], "offlineTests": result["offlineTests"],
            "scheduled": index["schedule"], "passedBehaviors": index["behaviorCounts"],
            "passedSteps": result["steps"]["passed"], "primaryRules": index["primaryRules"],
            "passedHistories": result["passed"], "comparisonVerdict": result["verdict"],
            "supplemental": dict(supplemental), "observer": observers,
            "v1": "passed"}


def main(path):
    import run
    plans = run.selected("core-v1", None)
    if path:
        print(json.dumps(publish(Path(path), plans, verify_index(plans)), indent=2, sort_keys=True))
    else:
        print(encoded(register(plans)).decode(), end="")
