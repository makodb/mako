"""Reproduce a focused CRUD argument audit and its paired history index."""

from collections import Counter
import hashlib
import json
from pathlib import Path
import re

import contract
import contract_export
import driver_scope
from mongo80 import crud_bulk, crud_pairs, crud_surface, crud_writes
import reference_report as audit
import sources


def selected(table):
    return [*crud_writes.wire_sort(), *crud_bulk.wire(), *crud_pairs.programs(table)]


def paired(table, plans, report):
    """Credit a pair only when both entire histories passed, including setup and readback."""
    clients = [p for p in plans if p.name.startswith("driver-")]
    scheduled = crud_pairs.summary(table, clients)
    expected = {(key, f["name"]) for key, binding in table.items() for f in binding["options"]
                if f["state"] in (crud_surface.PUBLIC, crud_surface.DEPRECATED, crud_surface.REJECT)}
    audit.require(expected == {(key, f) for key, fields in scheduled.items() for f in fields},
                  "incomplete CRUD argument schedule")
    failed = {row["history"] for row in report["failures"]}
    audit.require(not report["blocked"] and not report["inapplicable"]
                  and failed <= {p.name for p in plans}
                  and len(plans) - len(failed) == report["passedHistories"], "unaccounted CRUD histories")
    scheduled_programs = {p.name: p for p in clients}
    rows = []
    for pair in crud_pairs.selections():
        binding = table[pair.key]
        spec, = [f for f in binding["options"] if f["name"] == pair.field]
        row = {"key": pair.key, "field": pair.field, "value": pair.value, "state": spec["state"],
               "source": binding["source"], "line": spec["line"], "rule": pair.rule}
        for case in ("omit", "set"):
            name = "driver-" + pair.stem + "_" + case
            plan = scheduled_programs.pop(name)
            i, = [i for i, step in enumerate(plan.steps, 1) if pair.rule in step.rules]
            audit.require(crud_pairs.VERSION in plan.steps[i - 1].rules, "missing command field guard")
            row[case] = {"name": name, "step": i, "passed": name not in failed}
        row["passed"] = row["omit"]["passed"] and row["set"]["passed"]
        rows.append(row)
    audit.require(not scheduled_programs, "unpaired CRUD plans")
    return rows


def verify(data):
    report = json.loads(data, object_pairs_hook=audit.unique)
    version, harness = contract.contract_id(), contract.harness_id()
    audit.require(report.get("wholeSuite") is True and report.get("specSHA256") == version
                  and report.get("harnessSHA256") == harness, "wrong CRUD report revision or partial suite")
    sources.verify_inventory()
    table = crud_surface.index(sources.rows("crud_bindings"))
    plans = selected(table)
    registry = contract.rulebook()
    manifest = contract_export.parse((sources.SPEC / "histories.sha256").read_text())
    actual = contract_export.verify((None, p, ()) for p in plans)
    audit.require(actual == report["historySHA256"], "argument suite manifest mismatch")
    result = audit.audit_one(("mongodb", crud_pairs.SUITE), plans, report, registry, manifest)
    rows = paired(table, plans, report)
    audit.require((version, harness) == (contract.contract_id(), contract.harness_id()), "inputs changed")
    return rows, result, report, {name: n for n, name in enumerate(manifest, 1)}


def markdown(revision, data):
    audit.require(re.fullmatch("[0-9a-f]{40}", revision), "full source revision required for links")
    rows, result, report, lines = verify(data)
    root = "https://github.com/makodb/mako/blob/" + revision + "/spec/mongodb/8.0/"
    driver = "https://github.com/mongodb/specifications/blob/" + driver_scope.REVISION + "/source/"
    steps = result["steps"]
    active = [r for r in rows if r["state"] != crud_surface.REJECT]
    negative = [r for r in rows if r["state"] == crud_surface.REJECT]
    counts = Counter(row["state"] for row in rows)
    server = sources.ORIGINS["release"]["version"]
    name = report["driverRuntime"]["libmongoc"]
    checks = report["publishedChecks"]
    yield "# CRUD argument checks"
    yield ""
    yield (f"On MongoDB Community {server} with libmongoc {name}, both calls passed for "
           f"**{sum(r['passed'] for r in active)} of {len(active)}** option positions across "
           f"{len(set(r['key'] for r in active))} method and model bindings. "
           f"These include {counts[crud_surface.DEPRECATED]} deprecated positions. "
           f"The separate invalid sort pair passed {sum(r['passed'] for r in negative)} of {len(negative)}.")
    yield ""
    yield (f"The [selection](crud-arguments.json) ran {report['histories']} histories, "
           f"including {report['histories'] - len(rows) * 2} independent raw command controls. "
           f"The primary model matched {steps['passed']} of {steps['total']} steps. "
           f"Separately, {sum(c['matched'] for c in checks)} of {len(checks)} public predictions matched. "
           f"All {result['offlineTests']:,} offline checks passed.")
    yield ""
    yield (f"Each [pair]({root}interface.md#matched-crud-arguments) changes one argument on two fresh fixtures. "
           "A pass requires every planned step, including the expected errors and any readback. "
           "The links point to the two frozen history digests. The numbers identify the monitored calls. "
           "A single value does not cover all types, combinations, deployment profiles or edge cases.")
    yield ""
    yield "## Separate predictions"
    yield ""
    for probe in checks:
        yield (f"- `{probe['rule']}` {'matched' if probe['matched'] else 'differed'} on "
               f"[`{probe['history']}`]({root}histories.sha256#L{lines[probe['history']]}) "
               f"at call {probe['step']}. The primary rule is `{probe['against']}`.")
    yield ""
    yield "## Paired inputs"
    yield ""
    yield ("The two insert models have no options of their own. Both appear in ordering checks. "
           "Later options and the excluded count field are listed in the "
           f"[declarations]({root}coverage.md#crud-driver-signatures).")
    yield ""
    yield "| Operation | Option | Supplied value | Omit | Set |"
    yield "|---|---|---|---|---|"
    for r in sorted(rows, key=lambda r: (r["key"], r["field"])):
        links = []
        for side in ("omit", "set"):
            site = r[side]
            label = "pass" if site["passed"] else "incomplete"
            links.append(f"[{label} {site['step']}]({root}histories.sha256#L{lines[site['name']]})")
        url = driver + r["source"].removeprefix("drivers/") + "#L" + str(r["line"])
        value = json.dumps(r["value"], ensure_ascii=False, sort_keys=True, separators=(",", ":"))
        suffix = "" if r["state"] == crud_surface.PUBLIC else " (" + r["state"] + ")"
        yield (f"| `{r['key']}` | [`{r['field']}`]({url}){suffix} | `{value}` | {links[0]} | {links[1]} |")
    yield ""
    yield "## Reproduction"
    yield ""
    yield f"Use the [frozen contract]({root}) at `{revision}` with the saved selection as input."
    yield ""
    yield f"- The contract digest is `{report['specSHA256']}`."
    yield f"- The harness digest is `{report['harnessSHA256']}`."
    yield f"- The selection SHA-256 is `{hashlib.sha256(data).hexdigest()}`."
    yield ""
    yield "```sh"
    yield "bash scripts/test_mongodb.sh crud-report --report /path/to/crud-arguments.json " + chr(92)
    yield "    --revision " + revision
    yield "```"


def render(path, revision):
    return "\n".join(markdown(revision, Path(path).read_bytes()))
