"""Reconcile stable request field occurrences against a complete MongoDB audit."""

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
import stable_fields as stable
import stable_restrictions
import stable_visibility
import strict_report


def reconcile(recorded, rows, names, selections, suites):
    fields, candidates = stable.inventory(rows)
    require(set(recorded) == {"inventorySHA256", "sitesSHA256", "sites"}
            and recorded["inventorySHA256"] == stable.fingerprint(fields), "different declaration inventory")
    sites = recorded["sites"]
    require(type(sites) is list and sites and recorded["sitesSHA256"] == stable.fingerprint(sites),
            "changed stable API evidence")
    required = {i for i, f in enumerate(fields) if f["command"] == "*" and f["path"] in ("apiVersion", "apiStrict")}
    missed = {}
    deployed = set()
    for suite in suites:
        if suite["target"] == "mongodb":
            deployed.add(suite["suite"])
            for failure in refs.not_passed(suite):
                k = failure["history"], failure["step"]
                identity = failure["command"], failure["profile"]
                require(missed.setdefault(k, identity) == identity, "inconsistent repeated command")
    require(set(selections) <= deployed, "missing deployment selection")
    failed = {name for name, _ in missed}
    previous, origins = None, {}
    results = []
    for site in sites:
        require(set(site) == {"history", "step", "command", "mode", "suite", "profile", "fields", "passed"},
                "wrong stable API site")
        name, n, cmd = site["history"], site["step"], site["command"]
        key = name, n
        require(name in names and type(n) is int and n > 0 and (previous is None or key > previous)
                and cmd in candidates and site["suite"] in selections and site["mode"] in stable.KINDS,
                "invalid, duplicated or unordered stable API position")
        previous = key
        origin = site["suite"], site["profile"], site["mode"] in ("client", "routed")
        require(type(site["profile"]) is str and site["profile"] and origins.setdefault(name, origin) == origin,
                "inconsistent stable API history")
        hits = site["fields"]
        require(type(hits) is list and all(type(i) is int for i in hits) and sorted(set(hits)) == hits
                and required <= set(hits) <= set(candidates[cmd]), "invalid stable field attribution")
        if site["mode"] == "sequence":
            require(cmd in ("insert", "update", "delete", "bulkWrite"), "non-write sequence")
        if site["mode"] == "routed":
            require(cmd in stable.ROUTED and site["profile"] == "router", "invalid routed transaction event")
        for i in hits:
            op = fields[i]["operation"]
            if op:
                require(any(fields[j]["path"] == "ops[]." + op for j in hits), "missing operation tag")
        require(site["passed"] is (key not in missed)
                and missed.get(key, (cmd, site["profile"])) == (cmd, site["profile"]), "wrong acceptance verdict")
        results.append({**site, "complete": name not in failed})
    return {"fields": fields, "commands": sorted(candidates), "sites": results}


def inspect(report, revision, verify_plans=False):
    commit, files = refs.revision_files(revision)
    refs.collect(report, files)
    names, rules, _ = refs.specification(files, report)
    evidence = report["commandEvidence"]
    require("api.stable_arguments" not in rules or "stableRestrictions" in evidence, "missing stable restrictions")
    require("stableEvidence" in evidence, "audit predates stable request evidence")
    rows, = assertion_evidence.read_inventory(commit, files, ("declarations",))
    data = reconcile(evidence["stableEvidence"], rows, names, evidence["suites"], report["suites"])
    require("client.stable_plain_greeting" not in rules or "stableVisibility" in evidence,
            "missing stable C comparisons")
    missed = {(f["history"], f["step"]) for s in report["suites"] if s["target"] == "mongodb"
              for f in s["failures"]}
    if "stableVisibility" in evidence:
        data["visibility"] = stable_visibility.reconcile(evidence["stableVisibility"], data["fields"],
                                                         data["sites"], names, missed)
    if "stableRestrictions" in evidence:
        strict_report.reconcile(evidence["strictEvidence"], rows, names, report["suites"], cursor=True)
        data.update(stable_restrictions.reconcile(evidence["stableRestrictions"], rows, data["sites"], names, missed))
    if verify_plans:
        verify_current(report, rows)
    origin = json.loads(files["origins.json"])["release"]
    data.update(revision=commit, contract=report["specSHA256"],
                source="https://github.com/{repository}/blob/{revision}/".format(**origin))
    positions = {line.split("  ", 1)[1]: n for n, line in enumerate(files["histories.sha256"].decode().splitlines(), 1)}
    for site in data["sites"]:
        site["line"] = positions[site["history"]]
    for item in data.get("restrictions", []):
        for probe in item["probes"]:
            probe["line"] = positions[probe["history"]]
            probe["controlLine"] = positions[probe["control"]]
    if "prepared" in data:
        data["prepared"]["line"] = positions[data["prepared"]["history"]]
    for comparison in data.get("visibility", []):
        for side in ("wire", "client"):
            item = comparison[side]
            item["line"] = positions[item["history"]]
    return data


def verify_current(report, rows):
    """Optional full projection check with a trusted, matching local checkout."""
    import contract
    import contract_export
    import sources
    require(contract.contract_id() == report["specSHA256"] and contract.harness_id() == report["harnessSHA256"],
            "use the audited checkout to recompile programs")
    missed = {(f["history"], f["step"]) for s in report["suites"] if s["target"] == "mongodb" for f in s["failures"]}
    programs = {h.name: (suite, h) for suite in ("all", *contract.PRIVATE_SUITES)
                for h in contract.compile_plans(suite)}
    actual = contract_export.hashes((None, h, ()) for _, h in programs.values())
    expected = contract_export.parse((sources.SPEC / "histories.sha256").read_text())
    require(all(expected.get(k) == v for k, v in actual.items()), "different program digest")
    result = stable.collect(programs, rows, missed)
    require(result == report["commandEvidence"]["stableEvidence"], "different stable API projections")
    if "stableVisibility" in report["commandEvidence"]:
        table = stable_visibility.validate(programs, rows, result["sites"], missed)
        require(table == report["commandEvidence"]["stableVisibility"], "different stable C comparisons")
    if "stableRestrictions" in report["commandEvidence"]:
        checks = stable_restrictions.validate(programs, rows, result["sites"], missed)
        require(checks == report["commandEvidence"]["stableRestrictions"], "different stable restrictions")


def summary(data):
    total = {}
    for kind, generic in (("local", False), ("generic", True)):
        keys = {i for i, f in enumerate(data["fields"]) if (f["command"] == "*") == generic}
        by_mode = {mode: {k for s in data["sites"] if s["mode"] == mode and s["passed"] for k in s["fields"]} & keys
                   for mode in stable.KINDS}
        covered = set().union(*by_mode.values())
        planned = {k for s in data["sites"] for k in s["fields"]} & keys
        complete = {k for s in data["sites"] if s["complete"] for k in s["fields"]} & keys
        total[kind] = {"declarations": len(keys), "planned": len(planned), "passed": len(covered),
                       "complete": len(complete), "both": len((by_mode["inline"] | by_mode["sequence"])
                                                             & (by_mode["client"] | by_mode["routed"])),
                       **{mode: len(v) for mode, v in by_mode.items()}}
    total["sites"] = len(data["sites"])
    total["passed"] = sum(s["passed"] for s in data["sites"])
    if "restrictions" in data:
        limits = data["restrictions"]
        probes = {(p["history"], p["step"]): p for item in limits for p in item["probes"]}
        total["restricted"] = {"fields": len(limits),
                               "ancestors": sum(r["reason"] == "unstable ancestor" for r in limits),
                               "uniqueProbes": len(probes),
                               "trials": sum(p["trialPassed"] for p in probes.values()),
                               "controls": sum(p["controlPassed"] for p in probes.values()),
                               "complete": sum(p["complete"] for p in probes.values())}
    return total


def markdown(data):
    counts = summary(data)
    source = data["source"]
    index = "https://github.com/makodb/mako/blob/" + data["revision"] + "/" + refs.PREFIX + "histories.sha256"
    grouped, commands = defaultdict(list), Counter()
    for site in data["sites"]:
        if site["passed"]:
            commands[site["command"], site["mode"]] += 1
        for i in site["fields"]:
            grouped[i, site["mode"]].append(site)
    lines = ["# Stable fields in strict API version one", "",
             f"Revision `{data['revision']}` has contract digest `{data['contract'][:16]}`.",
             f"The audit SHA-256 is `{data['auditSHA256']}`.", "",
             f"MongoDB passed {counts['passed']:,}/{counts['sites']:,} selected command steps.",
             "This index counts required field occurrences on successful strict commands.",
             "Each step must pass every scheduled copy. Explicit item errors and write",
             "concern errors receive no credit. A pass proves acceptance of the tested",
             "value and context. Some fields may be ignored. Full history credit",
             "requires a step in a history with every primary check passing.", "",
             "The simple C column requires one mandatory command-started event and a",
             "positive server reply. Routed C calls require matching started and",
             "succeeded events on one server, including for abort. A recovery token",
             "checked as an opaque document earns no credit for its contents. Optional fields,",
             "redacted bodies and unobserved settings receive no C credit. Shared",
             "generic arguments count once, separately from command-local declarations.",
             "A local declaration owns an overlapping spelling. Each bulk write variant",
             "requires a matching operation tag in the same array element.", "",
             "| Scope | Declarations | Planned | Passed | Complete history | Inline | Sequence | Simple C | Routed C | Wire and C |",
             "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|"]
    for kind in ("local", "generic"):
        row = counts[kind]
        lines.append(f"| {kind} | {row['declarations']} | {row['planned']} | {row['passed']} | {row['complete']} | "
                     f"{row['inline']} | {row['sequence']} | {row['client']} | {row['routed']} | {row['both']} |")
    lines += ["", "## Successful steps per command", "",
              "| Command | Inline | Sequence | Simple C | Routed C |", "|---|---:|---:|---:|---:|"]
    for cmd in data["commands"]:
        lines.append(f"| `{cmd}` | " + " | ".join(str(commands[cmd, mode]) for mode in stable.KINDS) + " |")
    if "restrictions" in data:
        lines.extend(restriction_table(data, counts["restricted"], index))
    if "visibility" in data:
        lines.extend(visibility_table(data, index))
    lines += ["", "## Declaration evidence", "",
              "Each linked cell gives passed and planned step counts. Its link points to",
              "one witness in the manifest, preferring a complete history. A dash means",
              "no qualifying step. The JSON form lists the exact history and step for",
              "each occurrence. The first excluded ancestor is shown where applicable.", "",
              "| Command | Declaration | Symbol | Inline | Sequence | Simple C | Routed C | Notes |",
              "|---|---|---|---:|---:|---:|---:|---|"]

    def cell(i, mode):
        sites = grouped[i, mode]
        if not sites:
            return "—"
        first = max(sites, key=lambda s: (s["complete"], s["passed"]))
        label = str(sum(s["passed"] for s in sites)) + "/" + str(len(sites))
        return f"[{label}]({index}#L{first['line']} \"{first['history']} step {first['step']}\")"

    for i, f in enumerate(data["fields"]):
        ref = f"{source}{f['source'].removeprefix('release/')}#L{f['line']}"
        cells = " | ".join(cell(i, mode) for mode in stable.KINDS)
        notes = []
        if f["unstableParent"]:
            notes.append(f"unstable ancestor `{f['unstableParent']}`")
        if f["ignored"]:
            notes.append("ignored in IDL")
        if f["command"] == "aggregate" and f["path"].split(".")[0] == "exchange":
            notes.append("internal producer only")
        if f["command"] == "hello" and f["path"].split(".")[0] == "internalClient":
            notes.append("internal negotiation")
        lines.append(f"| `{f['command']}` | [`{f['path']}`]({ref}) | `{f['symbol']}` | {cells} | {', '.join(notes)} |")
    return "\n".join(lines) + "\n"


def visibility_table(data, index):
    lines = ["", "## Strict wire fields without a planned visible C acceptance", "",
             "The C control may be a redacted reply, a rejection or a successful",
             "command that omits the field. Each verdict applies to the identified",
             "step. These controls receive no acceptance credit for the listed fields.",
             "This table covers differences in the planned tests. Failures on a",
             "scheduled C acceptance remain in the declaration table below.", "",
             "| Command | Fields | Wire success | C comparison | C step |",
             "|---|---|---|---|---|"]

    def link(point):
        label = "pass" if point["passed"] else "fail"
        return f'[{label}, step {point["step"]}]({index}#L{point["line"]} "{point["history"]}")'

    for row in data["visibility"]:
        fields = [data["fields"][i] for i in row["fields"]]
        paths = ", ".join(f'`{f["path"]}`' for f in fields)
        lines.append(f'| `{fields[0]["command"]}` | {paths} | {link(row["wire"])} | '
                     f'{row["kind"]} | {link(row["client"])} |')
    return lines


def restriction_table(data, limits, index):
    prepared = data["prepared"]
    complete = "successful" if prepared["complete"] else "incomplete or unsuccessful"
    lines = ["", "## Stable declarations with restricted use", "",
             f"{limits['fields']} local declarations have no planned strict success. For {limits['ancestors']},",
             "a rejection occurs at an unstable ancestor and cannot test the descendant in isolation.",
             "The encrypted schema requires an excluded array. Session termination requires a parent.",
             "The temporary flag serves internal output commands. An unprepared commit disallows",
             f"a timestamp. The [unversioned prepared transaction]({index}#L{prepared['line']})",
             f"was {complete} and supplies no strict credit.", "",
             f"Across {limits['uniqueProbes']} distinct trials, {limits['trials']} rejection checks and",
             f"{limits['controls']} paired controls passed. {limits['complete']} pairs passed both entire histories.",
             "Some trials cover a shared ancestor. Each row links the trial and its control",
             "by step number. See the strict field audit for the separate interpretations.", "",
             "| Command | Field | Condition | Role | Code | Trial | Control | Both histories |",
             "|---|---|---|---|---|---|---|---|"]
    for rule in data["restrictions"]:
        field = data["fields"][rule["field"]]
        for probe in rule["probes"]:
            trial = "pass" if probe["trialPassed"] else "fail"
            control = "pass" if probe["controlPassed"] else "fail"
            paired = "pass" if probe["complete"] else "fail"
            lines.append(f"| `{field['command']}` | `{field['path']}` | {rule['reason']} | {probe['role']} | "
                         f"{probe['code']} | [{trial} {probe['step']}]({index}#L{probe['line']}) | "
                         f"[{control} {probe['controlStep']}]({index}#L{probe['controlLine']}) | {paired} |")
    return lines


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--json", action="store_true")
    parser.add_argument("--verify-plans", action="store_true",
                        help="also recompile and hash every public program in the matching local checkout")
    parser.add_argument("report", type=Path)
    args = parser.parse_args(argv)
    try:
        data = args.report.read_bytes()
        report = json.loads(data, object_pairs_hook=assertion_evidence.unique)
        result = inspect(report, args.revision, args.verify_plans)
        result["auditSHA256"] = hashlib.sha256(data).hexdigest()
        if args.json:
            print(json.dumps({**result, "summary": summary(result)}, sort_keys=True, indent=2))
        else:
            sys.stdout.write(markdown(result))
    except (ValueError, KeyError, TypeError, OSError, subprocess.CalledProcessError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
