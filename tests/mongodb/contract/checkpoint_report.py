"""Describe the size and remaining work of one frozen MongoDB validation run."""

import argparse
from collections import Counter, defaultdict
import hashlib
import json
from pathlib import Path

import assertion_evidence
import command_report
import option_report
import reference_findings as refs
from reference_findings import require


def rule_counts(data, registry):
    """Check full and partial credit against the gap rows before counting by layer."""
    gaps = data["gaps"]
    require(not data["unscheduled"] and data["registered"] == data["scheduled"] == len(registry)
            and gaps.keys() <= registry.keys(), "missing or unknown rule")
    layers = defaultdict(Counter)
    for key, rule in registry.items():
        status = "all"
        if key in gaps:
            row = gaps[key]
            require(type(row["passed"]) is int and type(row["planned"]) is int
                    and 0 <= row["passed"] < row["planned"], "invalid rule credit")
            for kind in ("profiles", "channels"):
                missed = row[kind]
                require(all(type(v) is int and v > 0 for v in missed.values())
                        and sum(missed.values()) == row["planned"] - row["passed"], "wrong rule deficit")
            status = "some" if row["passed"] else "none"
        layers[rule["layer"]][status] += 1
    totals = sum(layers.values(), Counter())
    require(dict(layers) == data["layers"] and totals["all"] == data["allSites"]
            and totals["all"] + totals["some"] == data["withCredit"], "wrong rule totals")
    return layers, totals


def first_differences(index):
    """Separate later differences without assuming an earlier one caused them."""
    counts, topics = Counter(), defaultdict(Counter)
    histories = set()
    for title, rows in index["topics"].items():
        for entry in rows:
            if entry["channel"] != "step":
                continue
            status = {True: "second", False: "neither", None: "single"}[entry.get("comparison", {}).get("matched")]
            if "earlierFailure" in entry:
                counts["later", status] += 1
                continue
            identity = entry["suite"], entry["history"]
            require(identity not in histories, "duplicate first difference")
            histories.add(identity)
            counts["first", status] += 1
            topics[title][status] += 1
    require(sum(counts.values()) == index["counts"]["failedSteps"], "unaccounted step")
    return counts, topics


def boundaries(rows):
    """Keep type and value contrasts, forwarding, process exits and unrestricted fields distinct."""
    counts, missing = Counter(), []
    for row in rows:
        def passed(key):
            return row.get(key, {}).get("passed", 0) > 0

        conditions = {"ordinary": passed("typePair") or passed("valuePair"),
                      "exit": passed("exitPair"), "service": passed("forwardedPair"),
                      "multiple": sum(item["passed"] > 0 for item in row.get("bsonTypes", {}).values()) >= 2}
        hits = [key for key, yes in conditions.items() if yes]
        if hits:
            counts[hits[0] if len(hits) == 1 else "overlap"] += 1
        else:
            name = option_report.selector(row)
            missing.append((name, passed("accepted") or passed("cleanExit")))
    return counts, sorted(missing)


def names(values):
    return ", ".join(f"`{name}`" for name in sorted(values)) or "None"


def markdown(audit, revision, digest):
    commit, files = refs.revision_files(revision)
    index = refs.collect(audit, files)
    manifest, registry, _ = refs.specification(files, audit)
    inventory, = assertion_evidence.read_inventory(commit, files, ("commands",))
    commands = audit["commandEvidence"]
    failed = [f for s in audit["suites"] if s["target"] == "mongodb" for f in refs.not_passed(s)]
    pages = command_report.reconcile(commands, inventory, manifest, {(f["history"], f["step"]) for f in failed})
    manual = option_report.cells(inventory, option_report.refinements(files["mongo80/fields.py"]))
    options = option_report.reconcile(commands, manual, manifest, failed)
    layers, totals = rule_counts(audit["ruleEvidence"], registry)
    outcomes, topics = first_differences(index)
    tests, missing = boundaries(options["options"])
    counts, calls = index["counts"], index["calls"]
    active = pages["active"]
    used = pages["totals"]["passed"]
    by_command = pages["commands"]
    exits = [n for n, r in by_command.items() if r.get("passed", {}).get("exit")]
    limited = [n for n, r in by_command.items() if r["scope"] != "removed" and n not in exits
               and not r["passed"].get("ok")]
    passed = counts["steps"] - counts["failedSteps"] - counts.get("unchecked", 0)
    require(passed == sum(s["steps"]["passed"] for s in audit["suites"] if s["target"] == "mongodb"),
            "wrong number of MongoDB matches")
    primary = sum(outcomes["first", key] for key in ("single", "neither"))
    open_topics = [(key, n["neither"], n["single"]) for key, n in topics.items() if n["single"] or n["neither"]]
    lines = [
        f"# MongoDB {audit['server']} validation checkpoint", "",
        f"Revision `{commit}` covers {len(manifest):,} histories in {index['selectionCount']} selections.",
        f"Audit SHA-256 `{digest}`.", "",
        "## Scope", "",
        f"- Of {active} active commands, {used['errorPages']} have a passing command error,",
        f"  {active - len(pages['missingEvents'])} have a required C event and {used['okPages']} have a successful reply.",
        f"  Clean exit applies to {names(exits)}. Commands with neither positive result are {names(limited)}.",
        f"- Of {options['distinct']} manual option paths, {options['totals']['accepted']['passed']} have a successful reply",
        f"  and {options['totals']['cleanExit']['passed']} have a clean exit.",
        f"- MongoDB matched {passed:,} of {counts['steps']:,} primary steps. {counts['failedSteps']:,} differed",
        f"  and {counts.get('unchecked', 0):,} had no verdict after an interruption.",
        *refs.shutdown_lines(index),
        f"- Private libmongoc {audit['libmongoc']} programs matched in "
        f"{counts['programs'] - counts['failedPrograms']:,} of {counts['programs']:,} cases.",
        f"  {calls['blockedByMissingURI']} calls lacked a URI handle. See the private comparison index for release controls.",
        "", "Each count describes the scheduled inputs on this revision. A successful request",
        "can ignore an option. A passing command example does not establish complete behavior.",
        "", "## Rule evidence", "",
        "| Layer | Every site passed | Some passed | None passed |", "|---|---:|---:|---:|"]
    for name, layer in [*sorted(layers.items()), ("Total", totals)]:
        lines.append(f"| {name} | {layer['all']:,} | {layer['some']:,} | {layer['none']:,} |")
    lines += ["", "A failure can withhold credit from several rules. Competing predictions are",
              "counted separately. These figures cannot estimate a percentage of the entire API.",
              "", "## First difference per scheduled MongoDB history", "",
              "| Position | Second prediction matched | Neither matched | No second verdict |",
              "|---|---:|---:|---:|"]
    for kind in ("first", "later"):
        lines.append(f"| {kind.title()} | {outcomes[kind, 'second']:,} | {outcomes[kind, 'neither']:,} | "
                     f"{outcomes[kind, 'single']:,} |")
    lines += ["", f"{primary:,} first differences across {len(open_topics)} topics lack a matching second prediction.",
              "Later differences retain their own verdicts. A second match leaves the primary",
              "difference open. The two checks can concern different fields.",
              "", "## Option controls", "",
              f"Ordinary success and rejection pairs cover {tests['ordinary']} paths. Additional paths use",
              f"two or more accepted BSON types ({tests['multiple']}), search forwarding to a scripted",
              f"service ({tests['service']}) or a clean exit paired with rejection ({tests['exit']}).",
              f"Paths in multiple categories are counted separately ({tests['overlap']}).",
              "", "The following paths have no passing control in those categories.", "",
              f"- With a successful request or exit — {names(k for k, v in missing if v)}",
              f"- Without a successful request or exit — {names(k for k, v in missing if not v)}",
              "", "## Topics without a matching second prediction on the first difference", "",
              "| Topic | Neither matched | No second verdict |", "|---|---:|---:|"]
    for key, neither, single in sorted(open_topics, key=lambda t: (-sum(t[1:]), t[0])):
        lines.append(f"| {key} | {neither} | {single} |")
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--revision", required=True)
    parser.add_argument("audit", type=Path)
    args = parser.parse_args()
    raw = args.audit.read_bytes()
    data = json.loads(raw, object_pairs_hook=assertion_evidence.unique)
    print(markdown(data, args.revision, hashlib.sha256(raw).hexdigest()))


if __name__ == "__main__":
    main()
