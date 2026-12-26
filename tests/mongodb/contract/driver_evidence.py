"""Relate the frozen driver text review to the scheduled rule verdicts."""

import argparse
from collections import Counter, defaultdict
import hashlib
import json
from pathlib import Path
import re

import assertion_evidence
import driver_review
import reference_findings as refs
from reference_findings import require
import rule_report


def classify(keys, gaps):
    """A rule missing from the gap table passed in full, after reconciliation."""
    if not keys:
        return "unlinked"
    if not any(key in gaps for key in keys):
        return "all"
    if all(key in gaps and gaps[key]["passed"] == 0 for key in keys):
        return "none"
    return "some"


def summarize(documents, registry, gaps):
    counts = driver_review.counts(documents)
    require(counts["total"] == counts["classified"] and counts["files"] == counts["reviewed"],
            "driver source review is incomplete")
    require(set(gaps) <= registry.keys(), "unknown rule in gap index")
    by_status = defaultdict(Counter)
    by_file = {}
    linked = Counter()
    missing = []
    for doc in documents:
        name = doc["source"]
        require(name not in by_file, "duplicate reviewed document")
        results = Counter()
        for item in doc["groups"]:
            keys = item["rules"]
            require(set(keys) <= registry.keys() and len(set(keys)) == len(keys), "invalid rule reference")
            status = item["status"]
            grade = classify(keys, gaps)
            by_status[status][grade] += 1
            results[status] += 1
            if status == "case":
                results["case_" + grade] += 1
                if grade == "none":
                    missing.append((name, item))
            linked.update(keys)
        require(results["case"] == sum(results["case_" + k] for k in ("all", "some", "none")),
                "case lacks a linked rule")
        by_file[name] = results
    for status, count in counts["byEntry"].items():
        require(sum(by_status[status].values()) == count, "lost review entry")
    unique = Counter(classify([key], gaps) for key in linked)
    return counts, by_status, by_file, unique, missing


def source_link(commit, name):
    anchor = re.sub(r"[^a-z0-9_-]", "", name.lower())
    return f"[{name}]({refs.BLOB}{commit}/{refs.PREFIX}driver-review.md#{anchor})"


def markdown(audit, revision, digest):
    commit, files = refs.revision_files(revision)
    _, registry, _ = refs.specification(files, audit)
    rule_report.reconcile(audit["ruleEvidence"], registry, audit["suites"], files)
    inventory, = assertion_evidence.read_inventory(commit, files, ("driver_scope",))
    ledger = json.loads(files["driver-review.json"], object_pairs_hook=driver_review.unique)
    documents = driver_review.review(inventory, registry, ledger)
    counts, results, by_file, unique, missing = summarize(documents, registry, audit["ruleEvidence"]["gaps"])
    n = counts["byEntry"]
    lines = [
        "# Driver review and validation evidence", "",
        f"Revision `{commit}`", "", f"Reconciled report SHA-256 `{digest}`", "",
        f"The review groups {counts['classified']:,} flagged lines from {counts['files']} documents into "
        f"{counts['entries']:,} entries. The review records scope. Validation records what happened to the "
        "rules named by each entry. One rule can appear in many entries and test other behavior too. "
        "A failure elsewhere can affect this table. A passing link cannot close an open or partial entry.", "",
        f"The {sum(unique.values()):,} distinct linked rules include {unique['all']:,} that passed at every site, "
        f"{unique['some']:,} that passed at some sites and {unique['none']:,} with no passing site. "
        "This includes separate predictions for conflicting sources.", "",
        "## Evidence by review status", "",
        "All means every named rule passed at every scheduled site. Some means at least one site passed "
        "and at least one did not. None means no site passed for any named rule. Unlinked means the entry "
        "names no rule. The unit in this table is a review entry.", "",
        "| Review status | All | Some | None | Unlinked | Total |",
        "|---|---:|---:|---:|---:|---:|",
    ]
    for status in driver_review.KINDS:
        g = results[status]
        lines.append(f"| {status} | {g['all']} | {g['some']} | {g['none']} | {g['unlinked']} | {n[status]} |")
    total = sum(results.values(), Counter())
    lines += [f"| Total | {total['all']} | {total['some']} | {total['none']} | {total['unlinked']} | "
              f"{counts['entries']:,} |", "",
              "## Cases with no passing site for any linked rule", ""]
    for name, item in sorted(missing, key=lambda pair: (pair[0], pair[1]["lines"][0])):
        rules = ", ".join(f"`{key}`" for key in item["rules"])
        lines.append(f"- {source_link(commit, name)} from line {item['lines'][0]} ({rules})")
    if not missing:
        lines.append("Every case names at least one rule with passing evidence.")
    lines += ["", "## Review queue by source", "",
              "Only entries marked case are split by validation outcome below. Follow each source link "
              "for its reviewed lines, scope and rules at this revision. The remaining columns cover "
              "open work, partial coverage and disputed interpretations. Design, context and other "
              "versions are included only in the preceding totals.", "",
              "| Source | Open | Partial | Disputed | Cases, all | Cases, some | Cases, none |",
              "|---|---:|---:|---:|---:|---:|---:|"]
    order = ("open", "partial", "dispute", "case_none", "case_some")
    for name, row in sorted(by_file.items(), key=lambda it: (*(-it[1][k] for k in order), it[0])):
        if any(row[k] for k in ("open", "partial", "dispute", "case")):
            lines.append(f"| {source_link(commit, name)} | {row['open']} | {row['partial']} | {row['dispute']} | "
                         f"{row['case_all']} | {row['case_some']} | {row['case_none']} |")
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--revision", required=True)
    parser.add_argument("audit", type=Path)
    args = parser.parse_args()
    raw = args.audit.read_bytes()
    report = json.loads(raw, object_pairs_hook=assertion_evidence.unique)
    print(markdown(report, args.revision, hashlib.sha256(raw).hexdigest()))


if __name__ == "__main__":
    main()
