"""Explain how independent source predictions affect the count of incomplete rules."""

import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path

import assertion_evidence
import reference_findings as refs
from reference_findings import require
import rule_report


GENERAL = "Other rules"
SEPARATE = "Independent predictions"
EVERY = "Every missed site"
SOME = "At least one, fewer than all"
NONE = "No missed site"


def summarize(registry, comparisons, details, gaps):
    """A match must be against this exact rule and the same reply, in this selection."""
    published = {key: r["publishedAgainst"] for key, r in registry.items() if "publishedAgainst" in r}
    require(set(published) == set(comparisons) and gaps.keys() == details.keys()
            and set(gaps) <= set(registry), "incomplete rule inventory")
    inverse, covered = set(), set()
    for key, group in comparisons.items():
        target = published[key]
        require(target in registry and target == group["against"] and target not in published
                and not group.get("unchecked") and group["sites"], "unbound comparison")
        sites = set()
        for site in group["sites"]:
            pos = site["suite"], site["history"], site["step"]
            require(pos not in sites and type(site["matched"]) is bool and type(site["stepPassed"]) is bool,
                    "duplicate or missing verdict")
            sites.add(pos)
            left, right = ("steps", *pos), ("probes", *pos)
            require((left in details.get(target, {})) != site["stepPassed"]
                    and (right in details.get(key, {})) != site["matched"], "different verdict at same site")
            if not site["matched"]:
                inverse.add((key, right))
                if site["stepPassed"]:
                    covered.add((key, right))
            elif not site["stepPassed"]:
                covered.add((target, left))
    require(inverse == {(key, point) for key, positions in details.items()
                        for point in positions if point[0] == "probes"}, "partial independent inventory")
    rules, pairs, checks = Counter(), Counter(), Counter()
    for key in registry:
        kind = SEPARATE if key in published else GENERAL
        if key not in gaps:
            rules[kind, "all"] += 1
            continue
        missed = details[key]
        deficit = gaps[key]["planned"] - gaps[key]["passed"]
        require(len(missed) == deficit > 0 and all((p[0] == "probes") == (key in published) for p in missed),
                "inconsistent missed rule positions")
        status = "some" if gaps[key]["passed"] else "none"
        rules[kind, status] += 1
        count = sum((key, pos) in covered for pos in missed)
        category = EVERY if count == deficit else SOME if count else NONE
        pairs[kind, category, status] += 1
        checks[kind, "matched"] += count
        checks[kind, "other"] += deficit - count
    return rules, pairs, checks


def markdown(audit, revision, digest):
    commit, files = refs.revision_files(revision)
    index = refs.collect(audit, files)
    _, registry, _ = refs.specification(files, audit)
    evidence = audit["ruleEvidence"]
    require(not index["counts"].get("unchecked"), "requires complete step verdicts")
    details = rule_report.reconcile(evidence, registry, audit["suites"], files)
    rules, pairs, checks = summarize(registry, index["comparisons"], details, evidence["gaps"])
    groups = (GENERAL, SEPARATE)
    require(sum(rules.values()) == len(registry) and sum(pairs.values()) == len(details)
            and sum(rules[group, "all"] for group in groups) == evidence["allSites"], "wrong split totals")
    lines = ["# Competing predictions and rule counts", "",
             f"Revision `{commit[:10]}` has {len(registry):,} scheduled rules. "
             f"{len(details):,} lack a pass at one or more positions.",
             f"Audit SHA-256 `{digest}`.", "",
             "Independent predictions are explicitly linked by `publishedAgainst` to a rule on the same",
             "MongoDB response. The other rules include server, wire, driver and private program",
             "checks. Some private programs also test different interpretations on separate inputs.",
             "Each rule belongs to one row. The split does not change any verdict.", "",
             "| Registered rules | Every site passed | Some passed | None passed | Total |",
             "|---|---:|---:|---:|---:|"]
    for group in groups:
        yes, some, none = [rules[group, k] for k in ("all", "some", "none")]
        lines.append(f"| {group} | {yes:,} | {some:,} | {none:,} | {yes + some + none:,} |")
    lines.extend(["", "## Evidence on the same response", "",
                  "For each incomplete rule, examine just the missed positions. An independent",
                  "prediction has a counterpart when the primary step passed. For a primary rule,",
                  "require a matching prediction explicitly attached to that rule. Shared obligations",
                  "on the same step get no such attribution. A different suite, history or step",
                  "cannot supply a counterpart. Private program checks have no same-response pair.", "",
                  "| Incomplete rules | Counterpart matched at | Some sites passed | None passed | Total |",
                  "|---|---|---:|---:|---:|"])
    for group in groups:
        for where in (EVERY, SOME, NONE):
            some, none = (pairs[group, where, status] for status in ("some", "none"))
            lines.append(f"| {group} | {where} | {some:,} | {none:,} | {some + none:,} |")
    lines.extend(["", "## Missed rule positions", "",
                  "A single failed step can withhold credit from several rules. These are occurrences,",
                  "so they cannot be added to the number of rules or failed operations.", "",
                  "| Type | Matching counterpart | No matching counterpart | Total |",
                  "|---|---:|---:|---:|"])
    for group in groups:
        matched, rest = (checks[group, status] for status in ("matched", "other"))
        lines.append(f"| {group} | {matched:,} | {rest:,} | {matched + rest:,} |")
    lines.extend(["", "Even when a counterpart matches, the two predicates can concern different fields.",
                  "Neither a match nor the absence of a match establishes a cause. No denominator in",
                  "this report measures the entire MongoDB interface."])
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
