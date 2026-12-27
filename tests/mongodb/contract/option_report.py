"""Inspect and reconcile option evidence in a frozen MongoDB reference audit.

Read the pinned inventory and manifest as data. Reconcile the recorded
examples and missed positions without running code from the old revision.
"""

import argparse
import ast
from collections import Counter, defaultdict
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tarfile

import assertion_evidence
import input_report
import reference_findings as refs
from reference_findings import require


ROLES = ("accepted", "typedOnError", "invalidType", "typePair", "valuePair")
PAIRS = ("typePair", "valuePair")
FORWARDED = ("forwardedType", "forwardedPair")
EXIT = ("cleanExit", "exitPair")
BSON_TYPES = (input_report.TYPES - {"int", "long"}) | {"int32", "int64"}


def refinements(source):
    """Read the historical type table as data. Never import an archived module."""
    found = [node.value for node in ast.parse(source).body if isinstance(node, ast.Assign)
             and any(isinstance(t, ast.Name) and t.id == "REFINEMENTS" for t in node.targets)]
    require(len(found) == 1 and isinstance(found[0], ast.Dict), "missing or ambiguous type table")
    rules = ast.literal_eval(found[0])
    require(len(rules) == len(found[0].keys), "duplicate option refinement")
    for key, value in rules.items():
        require(type(key) is tuple and len(key) == 4 and type(key[0]) is str and integer(key[1], 1)
                and type(key[2]) is str and (key[3] is None or type(key[3]) is str)
                and type(value) is tuple and len(value) == 2 and all(type(v) is str and v for v in value),
                "invalid option refinement")
    return rules


def cells(commands, overrides=None):
    """Resolve included tables and repeated rows with the pinned type refinements."""
    root = str(refs.ROOT / refs.PREFIX)
    if root not in sys.path:
        sys.path.insert(0, root)
    from mongo80 import fields
    if overrides is None:
        overrides = fields.REFINEMENTS
    result = {}
    for page in commands:
        command = page["command"]
        for table in page["tables"]:
            for line, symbol in table["rows"].items():
                label = table.get("types", {}).get(line)
                if "source" in table:
                    key = command, table["includeLine"], table["source"], table["line"]
                    role, path, info = fields.included(key, int(line), symbol)
                    label = info.get("effectiveType", label)
                else:
                    role, path = fields.locate(command, table["line"], int(line), symbol)
                    label, _ = overrides.get((command, int(line), path, label), (label, None))
                if role != "option":
                    continue
                source = table.get("source", "manual/reference/command/" + command + ".txt")
                row = result.setdefault((command, path), {"type": label, "cells": []})
                require(row["type"] == label, "inconsistent option label")
                row["cells"].append(source + "#L" + line)
    return result


def integer(n, lower=0):
    return type(n) is int and n >= lower


def check_site(site, command, paired, names, suites, failed, *, miss=False):
    history, profile, step = site["history"], site["profile"], site["step"]
    require(history in names and site["suite"] in suites and type(profile) is str and profile and integer(step, 1),
            "invalid option witness")
    at = [step]
    if paired:
        require(integer(site["control"], 1) and site["control"] != step, "invalid control position")
        at.append(site["control"])
    else:
        require("control" not in site, "unexpected control position")
    # A second selection can repeat a history. One failed copy removes credit.
    missing = []
    for n in at:
        key = history, n
        if key in failed:
            require(failed[key] == (profile, command), "wrong failed option command")
            missing.append(n)
    require(site["verified"] is (not missing), "option witness verdict mismatch")
    if miss:
        require(missing and site["positions"] == sorted(missing)
                and all(integer(n, 1) for n in site["positions"]), "uncredited option positions changed")
    else:
        require("positions" not in site, "unexpected missed positions")


def audit_entry(row, role, names, suites, failed):
    entry = row[role]
    planned, passed = entry["planned"], entry["passed"]
    missed, example = entry.get("uncredited", []), entry["example"]
    require(integer(planned, 1) and integer(passed) and type(missed) is list and passed + len(missed) == planned,
            "inconsistent option counts")
    paired = role in PAIRS or role in ("forwardedPair", "exitPair")
    if role in EXIT:
        require(row["command"] == "shutdown" and all(x["profile"] == "private-shutdown" for x in (example, *missed)),
                "exit outside a private shutdown")
    if role in FORWARDED:
        prefix = {"createSearchIndexes": "indexes[].definition.", "updateSearchIndex": "definition."}
        require(row["command"] in prefix and row["path"].startswith(prefix[row["command"]])
                and all(x["profile"] == "search-peer" for x in (example, *missed)),
                "forwarding outside a Search definition")
    check_site(example, row["command"], paired, names, suites, failed)
    require(example["verified"] == bool(passed), "example does not establish option credit")
    seen = set()
    for item in missed:
        check_site(item, row["command"], paired, names, suites, failed, miss=True)
        key = item["history"], item["step"], item.get("control")
        require(key not in seen, "duplicate uncredited attempt")
        seen.add(key)
    require(passed or any({k: v for k, v in item.items() if k != "positions"} == example for item in missed),
            "missing uncredited example")


def totals(rows, status):
    result = Counter()
    for row in rows:
        for role in (*ROLES, *FORWARDED, *EXIT):
            result[role] += bool(row.get(role, {}).get(status))
        result["paired"] += any(row.get(k, {}).get(status) for k in PAIRS)
    return result


def audit_types(row, names, suites, missed):
    positive = row.get("cleanExit", row.get("accepted"))
    shapes = row.get("bsonTypes", {})
    require(type(shapes) is dict and set(shapes) <= BSON_TYPES
            and bool(positive) == bool(shapes), "missing or unknown BSON type")
    if not positive:
        return
    seen = set()
    for name, entry in shapes.items():
        audit_entry({"command": row["command"], name: entry}, name, names, suites, missed)
        # Uncredited examples must already be included among the misses.
        example = [entry["example"]] if entry["passed"] else []
        for site in [*example, *entry.get("uncredited", [])]:
            key = site["history"], site["step"]
            require(key not in seen, "one option site reported under different BSON types")
            seen.add(key)
    for status in ("planned", "passed"):
        require(sum(v[status] for v in shapes.values()) == positive[status], "BSON counts disagree")
    lost = [v for item in shapes.values() for v in item.get("uncredited", [])]
    require(sorted(json.dumps(v, sort_keys=True) for v in lost) ==
            sorted(json.dumps(v, sort_keys=True) for v in positive.get("uncredited", [])), "BSON misses disagree")


def reconcile(data, manual, names, failures):
    evidence = data["optionEvidence"]
    rows = evidence["options"]
    require([(r["command"], r["path"]) for r in rows] == sorted(manual), "missing, repeated or changed option")
    require(integer(evidence["distinct"]) and len(rows) == evidence["distinct"], "wrong option path count")
    missed = {}
    for f in failures:
        key, identity = (f["history"], f["step"]), (f["profile"], f["command"])
        require(missed.setdefault(key, identity) == identity, "inconsistent repeated verdict")
    raw = data["paths"]["manualOptions"]
    counts = Counter()
    for row in rows:
        expected = manual[row["command"], row["path"]]
        require({k: row[k] for k in expected} == expected, "option cell or type mismatch")
        require(set(row) <= {"command", "path", "type", "cells", "bsonTypes", *ROLES, *FORWARDED, *EXIT},
                "unknown option role")
        shapes = "unrestricted" in evidence and row["type"].lower() in ("any", "bson type")
        require(shapes or "bsonTypes" not in row, "BSON types outside unrestricted path")
        for role in (*ROLES, *FORWARDED, *EXIT):
            if role in row:
                audit_entry(row, role, names, data["suites"], missed)
        for role, other in zip((*PAIRS, "forwardedPair", "exitPair"),
                               ("invalidType", "typedOnError", "forwardedType", "invalidType"), strict=True):
            if role in row:
                positive = "cleanExit" if role == "exitPair" else "accepted"
                require(positive in row and other in row, "pair without both roles")
                if row[role]["passed"]:
                    require(row[positive]["passed"] and row[other]["passed"], "pair without passing roles")
        if shapes:
            audit_types(row, names, data["suites"], missed)
        n = len(row["cells"])
        counts["total"] += n
        if "accepted" in row:
            counts["plannedPositive"] += n
            counts["passedPositive"] += n if row["accepted"]["passed"] else 0
    require(integer(evidence["cells"]) and evidence["cells"] == counts["total"]
            and all(counts[k] == raw.get(k, 0) for k in ("total", "plannedPositive", "passedPositive")),
            "manual cell counts disagree")
    predicted = {s: totals(rows, s) for s in ("planned", "passed")}
    extra = FORWARDED if any(set(FORWARDED).intersection(row) for row in rows) else ()
    if any(set(EXIT).intersection(row) for row in rows):
        extra += EXIT
    expected = {k: {s: values[k] for s, values in predicted.items()} for k in (*ROLES, "paired", *extra)}
    require(json.dumps(expected, sort_keys=True) == json.dumps(evidence["totals"], sort_keys=True),
            "option role totals disagree")
    if "unrestricted" in evidence:
        any_type = [r for r in rows if r["type"].lower() in ("any", "bson type")]
        expected = {"paths": len(any_type)}
        for status in ("planned", "passed"):
            expected[status] = sum(sum(e[status] > 0 for e in r.get("bsonTypes", {}).values()) >= 2
                                   for r in any_type)
        require(json.dumps(expected, sort_keys=True) == json.dumps(evidence["unrestricted"], sort_keys=True),
                "unrestricted totals disagree")
    return evidence


def inspect(report, revision):
    commit, files = refs.revision_files(revision)
    require("optionEvidence" in report["commandEvidence"], "audit predates option evidence")
    refs.collect(report, files)
    names, _, _ = refs.specification(files, report)
    inventory, = assertion_evidence.read_inventory(commit, files, ("commands",))
    failed = [f for s in report["suites"] if s["target"] == "mongodb" for f in refs.not_passed(s)]
    manual = cells(inventory, refinements(files["mongo80/fields.py"]))
    result = reconcile(report["commandEvidence"], manual, names, failed)
    data = report["commandEvidence"]
    if "inputEvidence" in data:
        declarations, = assertion_evidence.read_inventory(commit, files, ("declarations",))
        missed = {(f["history"], f["step"]): (f["profile"], f["command"]) for f in failed}
        result["inputEvidence"] = input_report.reconcile(
            data["inputEvidence"], input_report.inventory(declarations), names, data["suites"], missed)
    if "mongo80/bson_option_values.py" in files:
        require("unrestricted" in result, "missing unrestricted BSON evidence")
    origin = json.loads(files["origins.json"])["manual"]
    source = "https://github.com/{repository}/blob/{revision}/{root}/".format(**origin)
    return {"revision": commit, "contract": report["specSHA256"], "manual": source, **result}


def selector(row):
    return row["command"] + "." + row["path"]


def focused(result, option):
    matches = [r for r in result["options"] if selector(r) == option]
    require(len(matches) == 1, "unknown or ambiguous option")
    row, = matches
    sources = [result["manual"] + c.removeprefix("manual/") for c in row["cells"]]
    return {k: result[k] for k in ("revision", "contract", "auditSHA256")} | {"option": row, "sources": sources}


def markdown(result):
    rows = result["options"]
    grouped = defaultdict(list)
    for row in rows:
        grouped[row["command"]].append(row)

    def link(row):
        source = result["manual"] + row["cells"][0].removeprefix("manual/")
        return f"[`{selector(row)}`]({source})"

    def summary(group):
        a, b = totals(group, "passed"), totals(group, "planned")
        return " | ".join(f"{a[k]}/{b[k]}" for k in (*ROLES, "paired"))

    lines = ["# Manual command option evidence", "",
             f"Revision `{result['revision']}` covers {result['cells']} manual option cells,",
             f"{result['distinct']} distinct paths and {len(grouped)} commands with option rows.",
             f"The reference audit has SHA-256 `{result['auditSHA256']}`.", "",
             "Each fraction counts distinct paths with at least one matching witness",
             "over paths with a scheduled witness. Every scheduled copy of that",
             "witness must pass. An accepted request can ignore an option. A typed",
             "field on an error can be unrelated to the error. An invalid type is a",
             "deliberate type mismatch with a predicted rejection. A pair changes",
             "only that path on one history and requires both a success and an error.",
             "Type pairs change the type. Value pairs use two compatible values.",
             "A path with both kinds counts once in the last column.", "",
             "| Command | Paths | Accepted | Typed on error | Invalid type | Type pair | Value pair | Either pair |",
             "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |",
             f"| **All** | {len(rows)} | {summary(rows)} |"]
    for cmd, group in grouped.items():
        lines.append(f"| `{cmd}` | {len(group)} | {summary(group)} |")
    if "unrestricted" in result:
        counts = result["unrestricted"]
        lines.extend(["", "## Unrestricted comment types", "",
                      f"Of {counts['paths']} unrestricted paths, {counts['planned']} have at least two scheduled "
                      f"BSON types and {counts['passed']} have at least two with passing evidence.",
                      "Count the supplied literal type on an accepted envelope or a clean shutdown.",
                      "The types can occur in different histories. This does not establish an effect on logging.",
                      "", "| Option | Passing BSON types | Scheduled without a pass |", "| --- | --- | --- |"])
        for row in rows:
            if row["type"].lower() not in ("any", "bson type"):
                continue
            types = row.get("bsonTypes", {})
            good = ", ".join(sorted(k for k, e in types.items() if e["passed"]))
            other = ", ".join(sorted(k for k, e in types.items() if not e["passed"]))
            lines.append(f"| {link(row)} | {good or '—'} | {other or '—'} |")
    exits = [r for r in rows if "cleanExit" in r]
    if exits:
        lines.extend(["", "## Clean process exits", "",
                      "A clean shutdown requires a closed stream and exit status zero.",
                      "The ordinary acceptance and pair columns exclude these controls.", ""])
        for row in exits:
            exit_status = row["cleanExit"]
            pair = row.get("exitPair", {})
            lines.append(f"* {link(row)} with {exit_status['passed']}/{exit_status['planned']} clean exits "
                         f"and {pair.get('passed', 0)}/{pair.get('planned', 0)} type pairs.")
    remote = [r for r in rows if "forwardedType" in r]
    if remote:
        a, b = totals(remote, "passed"), totals(remote, "planned")
        lines.extend(["", "## Search definition forwarding", "",
                      f"Of {b['forwardedType']} paths with a mistyped field in the service request,",
                      f"{a['forwardedType']} matched the forwarding and error propagation checks.",
                      f"Both that check and its control passed on {a['forwardedPair']} of",
                      f"{b['forwardedPair']} paths. The scripted service supplies the error.",
                      "The local rejection and pair columns above exclude those service errors.",
                      "Hosted validation remains untested.", ""])
        for row in remote:
            pair = row.get("forwardedPair", {})
            lines.append(f"* {link(row)} with {pair.get('passed', 0)}/{pair.get('planned', 0)} passing pairs.")
    lines.extend(["", "## Paths without a matched positive request", "",
                  "This count excludes clean process exits. A path tested only on an",
                  "error also receives no positive credit.", ""])
    empty = [r for r in rows if not r.get("accepted", {}).get("passed")]
    lines.extend(["* " + link(row) for row in empty] or ["All paths have a matched positive request."])
    lines.extend(["", "## Uncredited rejections and pairs", "",
                  "Each line identifies uncredited steps in one planned witness. A missed",
                  "control can affect several pairs. Other successful attempts remain in",
                  "the table. The JSON lookup also lists uncredited ordinary requests.", ""])
    missed = []
    for row in rows:
        for role in ("invalidType", *PAIRS, *FORWARDED, *EXIT):
            for item in row.get(role, {}).get("uncredited", []):
                context = f"`{item['suite']}/{item['profile']}/{item['history']}`"
                steps = ", ".join(map(str, item["positions"]))
                pair = f" with control {item['control']}" if "control" in item else ""
                missed.append(f"* {link(row)} {role} in {context} at {item['step']}{pair}. Failed positions {steps}.")
    lines.extend(missed or ["All scheduled rejections and pairs passed."])
    if "inputEvidence" in result:
        lines.extend(input_report.markdown(result["inputEvidence"]))
    return "\n".join(lines) + "\n"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("audit", type=Path)
    parser.add_argument("--revision", required=True, help="immutable specification revision")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--option", help="exact command.path selector, including any array markers")
    group.add_argument("--json", action="store_true", help="full verified option index")
    args = parser.parse_args(argv)
    try:
        data = args.audit.read_bytes()
        result = inspect(json.loads(data, object_pairs_hook=assertion_evidence.unique), args.revision)
        result["auditSHA256"] = hashlib.sha256(data).hexdigest()
        if args.option is not None:
            result = focused(result, args.option)
        elif not args.json:
            print(markdown(result), end="")
            return
        print(json.dumps(result, indent=2, sort_keys=True))
    except (OSError, SyntaxError, TypeError, KeyError, ValueError, subprocess.CalledProcessError, tarfile.TarError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
