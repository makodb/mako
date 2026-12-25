"""Reconcile each pinned command page with raw outcomes and required C events."""

import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tarfile

import assertion_evidence
import reference_findings as refs
from reference_findings import require


OUTCOMES = ("ok", "error", "exit", "silent", "interrupted", "alternative")
OTHER = OUTCOMES[3:]
COLUMNS = ("ok", "error", "exit")


def counts(group, allowed):
    require(type(group) in (dict, Counter) and group.keys() <= set(allowed)
            and all(type(n) is int and n > 0 for n in group.values()), "invalid counts")
    return Counter(group)


def reconcile(data, inventory, manifest, failed):
    pages = data["commands"]
    expected = {r["command"]: r["deployments"]["scope"] for r in inventory}
    require(len(expected) == len(inventory) and pages.keys() == expected.keys(), "command inventory mismatch")
    require(len(data["suites"]) == len(set(data["suites"])), "repeated command suite")
    require("eventExamples" not in data or data["eventExamples"] is True, "invalid event example flag")
    located = set()
    totals = {"planned": Counter(), "passed": Counter()}
    events = Counter()
    missing = []

    def witness(site, event=False):
        keys = {"history", "suite", "profile", "step"} | ({"event"} if event else set())
        require(site.keys() == keys and site["history"] in manifest and site["suite"] in data["suites"]
                and type(site["profile"]) is str and site["profile"]
                and type(site["step"]) is int and site["step"] > 0, "invalid command example")
        if event:
            require(type(site["event"]) is int and site["event"] > 0, "invalid event position")
        key = site["history"], site["step"]
        require(key not in failed, "failed example")
        pos = (*key, site.get("event", 0))
        require(pos not in located, "duplicate example position")
        located.add(pos)

    for name, row in pages.items():
        require(row["scope"] == expected[name], "command scope mismatch")
        if row["scope"] == "removed":
            require(set(row) == {"scope"}, "evidence on removed command")
            continue
        planned = counts(row["planned"], OUTCOMES)
        passed = counts(row.get("passed", {}), OUTCOMES)
        require(planned and passed <= planned, "invalid raw command counts")
        by_profile = Counter()
        for profile, values in row.get("profiles", {}).items():
            require(profile and values, "empty profile")
            by_profile.update(counts(values, OUTCOMES))
        require(by_profile == passed, "profile totals disagree")
        require(row.get("example", {}).keys() == passed.keys(), "missing raw example")
        for kind, site in row.get("example", {}).items():
            witness(site)
            require(kind in row["profiles"].get(site["profile"], {}), "example on wrong profile")
        required = counts(row.get("requiredEvents", {}), ("passed", "uncredited"))
        events.update(required)
        if not required["passed"]:
            missing.append(name)
        require(("eventExample" in row) == (bool(required["passed"]) and "eventExamples" in data),
                "missing or unexpected event example")
        if "eventExample" in row:
            witness(row["eventExample"], True)
        for group, outcomes in (("planned", planned), ("passed", passed)):
            total = totals[group]
            total["raw"] += outcomes.total()
            for role in COLUMNS:
                total[role + "Pages"] += int(bool(outcomes[role]))
            total["bothPages"] += int(bool(outcomes["ok"] and outcomes["error"]))

    active = sum(scope != "removed" for scope in expected.values())
    require(type(data["active"]) is int and active == data["active"], "active page count mismatch")
    totals["planned"]["requiredEvents"] = events.total()
    totals["passed"]["requiredEvents"] = events["passed"]
    for group, total in totals.items():
        for k, n in total.items():
            require(type(data[group][k]) is int and data[group][k] == n, f"{group} {k} mismatch")
    return {"commands": pages, "totals": totals, "active": active, "missingEvents": sorted(missing),
            "eventExamples": "eventExamples" in data}


def verify_current(report, failed):
    """Recompile only a trusted local checkout matching both audit digests."""
    if __name__ == "__main__":
        sys.path.insert(0, str(refs.ROOT / refs.PREFIX))
    import command_evidence
    import contract
    import contract_export
    import sources
    require(contract.contract_id() == report["specSHA256"] and contract.harness_id() == report["harnessSHA256"],
            "use the audited checkout to recompile programs")
    data = report["commandEvidence"]
    suites = {s: contract.compile_plans(s) for s in ("all", *contract.PRIVATE_SUITES)}
    sites = command_evidence.Sites(suites)
    require(sites.suites == data["suites"] and len(sites.programs) == data["programs"], "different public programs")
    missed = {}
    for name, step in failed:
        if name in sites.programs:
            missed.setdefault(name, set()).add(step)
    for name, (suite, plan) in sites.programs.items():
        sites.record(suite, plan, len(plan.steps), missed.get(name, set()))
    actual = contract_export.hashes((None, h, ()) for _, h in sites.programs.values())
    expected = contract_export.parse((sources.SPEC / "histories.sha256").read_text())
    require(all(expected.get(k) == v for k, v in actual.items()), "different program digest")
    pages, planned, passed, _, _, active = sites.outcomes()
    require(planned == data["planned"] and passed == data["passed"] and active == data["active"],
            "different command totals")
    for name, row in pages.items():
        recorded = data["commands"][name]
        require(all(row.get(k) == recorded.get(k) for k in
                    ("scope", "planned", "passed", "profiles", "example", "requiredEvents", "eventExample")),
                f"different outcome projection for {name}")


def inspect(report, revision, verify_plans=False):
    commit, files = refs.revision_files(revision)
    refs.collect(report, files)
    manifest = {s.split("  ", 1)[1]: i for i, s in enumerate(files["histories.sha256"].decode().splitlines(), 1)}
    inventory, = assertion_evidence.read_inventory(commit, files, ("commands",))
    deployments = {s["suite"]: s for s in report["suites"] if s["target"] == "mongodb"}
    require(set(report["commandEvidence"]["suites"]) <= deployments.keys(), "unknown command suite")
    failed = {(f["history"], f["step"]) for s in deployments.values() for f in refs.not_passed(s)}
    data = reconcile(report["commandEvidence"], inventory, manifest, failed)
    if verify_plans:
        verify_current(report, failed)
    return {"revision": commit, "contract": report["specSHA256"], **data}, manifest


def markdown(data, manifest):
    root = refs.BLOB + data["revision"] + "/" + refs.PREFIX
    pages = data["commands"]
    total = data["totals"]
    passed, planned = total["passed"], total["planned"]
    active = data["active"]
    absent = data["missingEvents"]
    lines = ["# Command outcomes and C command events", "",
             f"Revision `{data['revision']}` has contract digest `{data['contract'][:16]}`.",
             f"The audit SHA-256 is `{data['auditSHA256']}`.", "",
             f"Of {len(pages)} command pages, {active} are active. {passed['okPages']} have a passing",
             f"success, {passed['errorPages']} a passing command error and {passed['bothPages']} both.",
             f"The number of commands with passing clean exits is {passed['exitPages']}.",
             f"{active-len(absent)} command names have a passing required C event.", "",
             f"Raw positions passed {passed['raw']:,}/{planned['raw']:,}. Mandatory started",
             f"events passed {passed['requiredEvents']:,}/{planned['requiredEvents']:,}.",
             "Each raw step counts once across scheduled copies. Other outcomes include silence,",
             "interruption and alternatives. The C column counts events on passing calls,",
             "including expected errors. A call can emit several events. Exclude optional",
             "events. An event can be redacted and does not establish a successful command.",
             "Search service histories use a private peer. A deployment restriction may",
             "allow only rejection. No row certifies completeness.", ""]
    if absent:
        lines.extend(["## Active commands without a passing required C event", "",
                      ", ".join(f"`{cmd}`" for cmd in absent) + ".", ""])
    lines.extend(["## Per-command evidence", "", "Each cell gives passed and planned counts. Links identify an example",
                  "in the frozen manifest. Use `--command` for the exact position and profile."])
    if not data["eventExamples"]:
        lines.append("This revision records event totals without individual event examples.")
    lines.extend(["", "| Command | Scope | Success | Error | Exit | Other | Required C events |",
                  "|---|---|---:|---:|---:|---:|---:|"])

    def ratio(n, all_n, site=None):
        if not all_n:
            return "—"
        text = f"{n:,}/{all_n:,}"
        if site:
            anchor = manifest[site["history"]]
            return f"[{text}]({root}histories.sha256#L{anchor})"
        return text

    for name, row in sorted(pages.items()):
        a, b = row.get("passed", {}), row.get("planned", {})
        values = [f"`{name}`", row["scope"]]
        values.extend(ratio(a.get(k, 0), b.get(k, 0), row.get("example", {}).get(k)) for k in COLUMNS)
        values.append(ratio(sum(a.get(k, 0) for k in OTHER), sum(b.get(k, 0) for k in OTHER)))
        counts = row.get("requiredEvents", {})
        values.append(ratio(counts.get("passed", 0), sum(counts.values()), row.get("eventExample")))
        lines.append("| " + " | ".join(values) + " |")
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("audit", type=Path)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--verify-plans", action="store_true", help="recompile on the trusted matching checkout")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--command")
    group.add_argument("--json", action="store_true")
    args = parser.parse_args()
    try:
        raw = args.audit.read_bytes()
        data, manifest = inspect(json.loads(raw, object_pairs_hook=assertion_evidence.unique), args.revision,
                                 args.verify_plans)
        data["auditSHA256"] = hashlib.sha256(raw).hexdigest()
        if args.command is not None:
            require(args.command in data["commands"], "unknown command")
            data = {k: data[k] for k in ("revision", "contract", "auditSHA256")} | {
                "command": args.command, "evidence": data["commands"][args.command]}
        elif not args.json:
            print(markdown(data, manifest), end="")
            return
        print(json.dumps(data, indent=2, sort_keys=True))
    except (OSError, KeyError, TypeError, ValueError, subprocess.CalledProcessError, tarfile.TarError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
