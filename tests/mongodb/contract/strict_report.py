"""Verify and render the strict version-one declaration audit without replaying old code."""

import argparse
from collections import Counter, defaultdict
import hashlib
import json
from pathlib import Path
import subprocess
import sys

import assertion_evidence
import reference_findings as refs
from reference_findings import require
import strict_fields as strict


def reconcile(recorded, rows, names, suites, *, cursor=False, count=False):
    """Withhold both failed and unexamined positions from positive evidence."""
    definitions = strict.definitions(rows)
    missed, probes = set(), {}
    for s in suites:
        if s["target"] != "mongodb":
            continue
        for f in refs.not_passed(s):
            name, n = f["history"], f["step"]
            if name not in definitions:
                continue
            commands = definitions[name]["commands"]
            require(s["suite"] == "all" and f["profile"] == "standalone" and (name, n) not in missed
                    and type(n) is int and 1 <= n <= len(commands) and f["command"] == commands[n - 1],
                    "wrong strict failure location")
            missed.add((name, n))
        for item in s.get("publishedChecks", []):
            name = item["history"]
            if name not in definitions:
                continue
            site = definitions[name]
            key = name, item["step"]
            require(s["suite"] == "all" and key not in probes and type(item["step"]) is int
                    and item["step"] in (site["trial"], site["control"])
                    and type(item["matched"]) is bool, "wrong strict comparison location")
            probes[key] = item
    expected = strict.evidence(rows, names, missed)
    require(json.dumps(recorded, sort_keys=True) == json.dumps(expected, sort_keys=True),
            "changed strict inventory, witness or result")
    for site in expected["sites"]:
        name = site["history"]
        client = site["mode"] == "client"
        keys = {}
        if (site["command"], site["path"]) == ("count", "fields"):
            keys["trial"] = "count_ignored"
        elif count and site["command"] == "count":
            keys["trial"] = {"encryptionInformation": "count_schema", "mirrored": "count_metadata",
                             "sampleId": "count_metadata"}[site["path"]]
        if site["role"] == "priority":
            keys["trial"] = "schema_strict_first"
        if cursor and site["command"] == "getMore":
            keys["trial"] = "more_admitted"
            keys["control"] = "more_admitted" if client else "more_closed"
        for which, key in keys.items():
            rule = ("client." if client else "api.") + key
            item = probes.pop((name, site[which]), None)
            require(item and item["rule"] == rule, "missing strict comparison")
            site["alternate" if which == "trial" else "alternateControl"] = item["matched"]
    require(not probes, "unexpected strict comparison")
    return expected


def snapshot(report, rows, names, rules):
    """Check only the independent comparisons declared at the frozen revision."""
    return reconcile(report["commandEvidence"]["strictEvidence"], rows, names, report["suites"],
                     cursor="api.more_closed" in rules, count="api.count_metadata" in rules)


def inspect(report, revision):
    commit, files = refs.revision_files(revision)
    refs.collect(report, files)
    names, rules, _ = refs.specification(files, report)
    evidence = report["commandEvidence"]
    require("strictEvidence" in evidence, "audit predates strict API field evidence")
    rows, = assertion_evidence.read_inventory(commit, files, ("declarations",))
    result = snapshot(report, rows, names, rules)
    origin = json.loads(files["origins.json"])["release"]
    result.update(revision=commit, contract=report["specSHA256"],
                  source="https://github.com/{repository}/blob/{revision}/".format(**origin))
    lines = files["histories.sha256"].decode().splitlines()
    positions = {line.split("  ", 1)[1]: i for i, line in enumerate(lines, 1)}
    for site in result["sites"]:
        site["line"] = positions[site["history"]]
    return result


def summary(data):
    paths, sites = data["paths"], data["sites"]
    counts = Counter()
    for fields in data["commands"].values():
        counts.update(fields)
    groups = defaultdict(list)
    for site in sites:
        groups[site["command"], site["path"]].append(site)
    comparisons = [s[k] for s in sites for k in ("alternate", "alternateControl") if k in s]

    def complete(key):
        return all(not s["missed"] for s in groups[key])
    single = {key for key, entries in groups.items() if any(s["role"] == "single" for s in entries)}
    sibling = groups.keys() - single
    return {"stability": dict(counts), "paths": len(paths), "roots": len(groups),
            "single": len(single), "passedSingle": sum(map(complete, single)),
            "siblings": len(sibling), "passedSiblings": sum(map(complete, sibling)),
            "histories": len(sites), "passedHistories": sum(not s["missed"] for s in sites),
            "steps": sum(len(s["commands"]) for s in sites), "missed": sum(len(s["missed"]) for s in sites),
            "controls": sum(s["control"] not in s["missed"] for s in sites),
            "trials": sum(s["trial"] not in s["missed"] for s in sites),
            "alternates": len(comparisons),
            "matchedAlternates": sum(comparisons)}


def markdown(data):
    total = summary(data)
    n = total["histories"]
    commands, generic = data["commands"], data["generic"]
    counts = total["stability"]
    root = "https://github.com/makodb/mako/blob/" + data["revision"] + "/" + refs.PREFIX
    grouped = defaultdict(list)
    for site in data["sites"]:
        grouped[site["command"], site["path"]].append(site)

    lines = ["# Strict Stable API v1 field evidence", "",
             f"Revision `{data['revision']}` has contract digest `{data['contract'][:16]}`.",
             f"The reference audit SHA-256 is `{data['auditSHA256']}`.", "",
             f"The pinned declaration inventory has {len(commands)} commands with API version one,",
             f"{counts['stable']} stable field declarations, {counts['internal']} internal declarations and",
             f"{total['paths']} unstable paths. Generic arguments are counted separately.",
             "The update and delete variants of bulkWrite share four stable path",
             "spellings and one internal path spelling. Both declarations count.",
             f"Of {total['roots']} first unstable paths, {total['single']} have trials with no",
             f"other unstable branch. {total['passedSingle']} passed every associated history.",
             f"The other {total['siblings']} require an unstable sibling. A rejection with that",
             "sibling present cannot identify which field caused it.", "",
             f"MongoDB passed {total['steps'] - total['missed']}/{total['steps']} steps and",
             f"{total['passedHistories']}/{n} complete histories. This includes {total['trials']}/{n}",
             f"trial steps and {total['controls']}/{n} control steps. Of {total['alternates']}",
             f"independent comparisons, {total['matchedAlternates']} matched. A separate match",
             "does not change a primary failure.", "",
             "## Release declarations", "",
             "| Command | Stable | Unstable | Internal | Unspecified |",
             "|---|---:|---:|---:|---:|"]
    for cmd, fields in [*sorted(commands.items()), ("GenericArguments", generic)]:
        values = " | ".join(str(fields.get(k, 0)) for k in ("stable", "unstable", "internal", "unspecified"))
        lines.append(f"| `{cmd}` | {values} |")
    lines += ["", "## Trials and controls", "",
              "Each link identifies the frozen history in the main standalone selection.",
              "The numbers are one-based trial and control positions. The last column",
              "lists every failed step, including setup and observations. A dash means",
              "none failed. A single branch can contain required unstable descendants.",
              "Only the first unstable path receives credit. Sequence denotes a raw",
              "OP_MSG with named document sequences. Client denotes a configured",
              "libmongoc client with monitored commands.", "",
              "For encrypted fields, single uses an empty array, populated adds a",
              "declaration and missing omits the required array. Sibling includes a",
              "state name and the required array. Priority supplies only the state name.",
              "The alternate tests strict rejection before the missing-field error.",
              "For count.fields it tests acceptance of an ignored option.", "",
              "| Command | First unstable path | Form | Mode | Trial / control | Code | Alternate | Failed steps |",
              "|---|---|---|---|---|---:|---|---|"]
    if any("alternateControl" in site for site in data["sites"]):
        index = lines.index("For count.fields it tests acceptance of an ignored option.") + 1
        lines[index:index] = ["For getMore the first alternate checks the final batch under the",
                              "matched settings interpretation. The second checks reuse after",
                              "exhaustion. Both are local verdicts on separate calls."]
    if any(s["command"] == "count" and s["path"] == "sampleId" and "alternate" in s for s in data["sites"]):
        index = lines.index("For count.fields it tests acceptance of an ignored option.") + 1
        lines[index:index] = ["The other count comparisons test an unchanged count for mirrored",
                              "or sampleId and a missing namespace error for encryptionInformation."]
    descendants = []
    for row in data["paths"]:
        path, command = row["path"], row["command"]
        href = data["source"] + row["source"].removeprefix("release/") + "#L" + str(row["line"])
        field = f"[`{path}`]({href})"
        if row["root"] != path:
            descendants.append(f"| `{command}` | {field} | `{row['root']}` |")
            continue
        for s in grouped[command, path]:
            failure = ", ".join(map(str, s["missed"])) or "—"
            alt = " / ".join("matched" if s[k] else "different"
                             for k in ("alternate", "alternateControl") if k in s) or "—"
            link = f"[{s['trial']} / {s['control']}]({root}histories.sha256#L{s['line']})"
            lines.append(f"| `{command}` | {field} | {s['role']} | {s['mode']} | {link} | "
                         f"{s['code']} | {alt} | {failure} |")
    lines += ["", "## Descendants without separate credit", "",
              "| Command | Unstable descendant | First unstable path |", "|---|---|---|", *descendants, ""]
    return "\n".join(lines)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--json", action="store_true")
    parser.add_argument("report", type=Path)
    args = parser.parse_args(argv)
    try:
        data = args.report.read_bytes()
        result = inspect(json.loads(data, object_pairs_hook=assertion_evidence.unique), args.revision)
        result["auditSHA256"] = hashlib.sha256(data).hexdigest()
        if args.json:
            print(json.dumps({**result, "summary": summary(result)}, sort_keys=True, indent=2))
        else:
            sys.stdout.write(markdown(result))
    except (ValueError, KeyError, TypeError, OSError, subprocess.CalledProcessError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
