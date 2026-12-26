"""Locate incomplete rules in a reference audit, including interrupted histories."""

import argparse
from collections import Counter, defaultdict
import hashlib
import json
from pathlib import Path

import assertion_evidence
import checkpoint_report
import reference_changes
import reference_findings as refs
from reference_findings import require


HISTORIES = refs.ROOT / refs.PREFIX / "validation" / "histories"


def interrupted(group, manifest):
    """Read only a content-addressed export from the frozen revision. Never infer a verdict."""
    refs.verify_unchecked(group, manifest.keys())
    steps = {}
    for site in group["uncheckedPositions"]:
        name, index = site["history"], site["step"]
        if name not in steps:
            digest = manifest[name]
            path = HISTORIES / (digest + ".json")
            require(path.is_file() and not path.is_symlink(), "missing frozen history " + digest)
            raw = path.read_bytes()
            require(hashlib.sha256(raw).hexdigest() == digest, "changed frozen history")
            plan = json.loads(raw, object_pairs_hook=assertion_evidence.unique)
            history = plan["history"]
            require(plan["format"] == "mongodb-8.0-history-v1" and name == history["name"] == plan["name"]
                    and history["profile"] == site["profile"], "wrong frozen history")
            steps[name] = history["steps"]["$tuple"]
        require(1 <= index <= len(steps[name]), "unchecked step outside history")
        step = steps[name][index - 1]
        require(step["$type"] in ("terms.Step", "owners.DataStep") and step.get("review") is None
                and step["request"]["$fields"][0][0] == site["command"], "unsupported unchecked step")
        yield {**site, "obligations": step["rules"]["$tuple"]}
    for name, rows in steps.items():
        require(any(site["history"] == name and site["step"] == len(rows)
                    for site in group["uncheckedPositions"]), "truncated unchecked suffix")


def locations(suites, manifest=None):
    """One position can withhold credit from several clauses. Count each exactly once."""
    by_rule = defaultdict(dict)

    def record(channel, suite, history, step, profile, rules):
        require(rules and len(rules) == len(set(rules)), "empty or repeated rule list")
        position = channel, suite, history, step
        for key in rules:
            require(position not in by_rule[key], "repeated rule position")
            by_rule[key][position] = profile

    for group in suites:
        suite = group["suite"]
        if group["target"] == "driver-model":
            for missed in group["failures"]:
                record("programs", suite, missed["history"], None, "driver-model/" + suite, missed["rules"])
            continue
        missed_steps, _ = refs.split_failures(group)
        tail = group.get("uncheckedPositions", [])
        require(group["target"] == "mongodb" and (not tail or manifest is not None)
                and not group.get("uncheckedComparisons")
                and group["steps"]["total"] == group["steps"]["passed"] + len(missed_steps) + len(tail),
                "need complete primary and independent verdicts")
        if tail:
            missed_steps.extend(interrupted(group, manifest))
        for missed in missed_steps:
            record("steps", suite, missed["history"], missed["step"], missed["profile"], missed["obligations"])
        for probe in group.get("publishedChecks", []):
            if not probe["matched"]:
                # The published summary omits the deployment profile for a probe.
                record("probes", suite, probe["history"], probe["step"], None, (probe["rule"],))
    return by_rule


def reconcile(evidence, registry, suites, files=None):
    """Require an exact deficit for every affected rule, channel and recorded profile."""
    checkpoint_report.rule_counts(evidence, registry)
    manifest = reference_changes.history_hashes(files["histories.sha256"]) if files is not None else None
    details = locations(suites, manifest)
    require(details.keys() == evidence["gaps"].keys(), "unexplained or missing rule deficit")
    by_channel, by_profile = Counter(), Counter()
    for key, misses in details.items():
        gap = evidence["gaps"][key]
        channels = Counter(pos[0] for pos in misses)
        require(channels == gap["channels"] and channels.keys() == gap["firstUncredited"].keys(),
                "changed rule channel")
        profiles = Counter(name for name in misses.values() if name is not None)
        require(profiles <= Counter(gap["profiles"]), "changed rule profile")
        for name, point in gap["firstUncredited"].items():
            pos = name, point["suite"], point["history"], point.get("step")
            require(pos in misses and point["profile"] in gap["profiles"]
                    and misses[pos] in (None, point["profile"]), "unverified example position")
        by_channel.update(channels)
        by_profile.update(gap["profiles"])
    for group, counts in (("profiles", by_profile), ("channels", by_channel)):
        recorded = evidence[group]
        require(counts.keys() <= recorded.keys()
                and all(row["planned"] - row["passed"] == counts[key] for key, row in recorded.items()),
                "unbalanced rule deficits in " + group)
    return details


def review_links(gaps, decisions):
    links = defaultdict(list)
    for key, decision in decisions.items():
        for related in decision.get("related", ()):
            links[related].append(key)
    return {key: ("direct", [key]) if key in decisions else (
        ("related", sorted(links[key])) if key in links else ("none", [])) for key in gaps}


def markdown(audit, revision, digest):
    commit, files = refs.revision_files(revision)
    refs.collect(audit, files)
    names, registry, decisions = refs.specification(files, audit)
    evidence = audit["ruleEvidence"]
    details = reconcile(evidence, registry, audit["suites"], files)
    gaps = evidence["gaps"]
    links = review_links(gaps, decisions)
    prefix = refs.BLOB + commit + "/" + refs.PREFIX
    rule_lines = {json.loads(line.rstrip(","))["id"]: n
                  for n, line in enumerate(files["rules.json"].decode().splitlines(), 1)
                  if line.startswith('  {"id":')}
    decision_lines = {line.split('"')[1]: n for n, line in enumerate(files["reviews.json"].decode().splitlines(), 1)
                      if line.startswith('    "') and line.endswith('": {')}
    history_lines = {line.split("  ", 1)[1]: n for n, line
                     in enumerate(files["histories.sha256"].decode().splitlines(), 1)}
    require(names == history_lines.keys() and gaps.keys() <= rule_lines.keys()
            and decisions.keys() <= decision_lines.keys(), "cannot link to the audited sources")

    def source(key):
        return f"[`{key}`]({prefix}rules.json#L{rule_lines[key]})"

    def location(point):
        anchor = history_lines[point["history"]]
        step = f" step {point['step']}" if "step" in point else ""
        return f"[`{point['history']}`]({prefix}histories.sha256#L{anchor}){step}"

    def review(key):
        kind, entries = links[key]
        if not entries:
            return "—"
        # Link the first review and state how many others mention this rule.
        count = f" (+{len(entries) - 1})" if len(entries) > 1 else ""
        return f"[{kind}]({prefix}reviews.json#L{decision_lines[entries[0]]}){count}"

    groups = Counter((bool(gaps[key]["passed"]), status) for key, (status, _) in links.items())
    complete = evidence["allSites"]
    lines = ["# Rules without full evidence", "",
             f"Revision `{commit}` has {len(registry):,} scheduled rules. All sites passed for {complete:,}.",
             f"The {len(gaps):,} other rules account for {sum(map(len, details.values())):,} missed rule checks.",
             f"Audit SHA-256 `{digest}`.", "",
             "Each row links to the exact clause, one missed location per channel and the decision ledger.",
             "A direct decision is filed under this rule. A related decision names the rule in its related",
             "list. A dash means neither link exists. A discussion elsewhere can still apply. Decisions",
             "do not supply test credit. A failed step can affect several rules, including shared checks",
             "of the message framing or cursor. These counts cannot identify the cause of a failure.", "",
             "| Evidence | Direct | Related only | No link | Total |", "|---|---:|---:|---:|---:|"]
    for partial, title in ((False, "None passed"), (True, "Some passed")):
        values = [groups[partial, kind] for kind in ("direct", "related", "none")]
        lines.append(f"| {title} | " + " | ".join(map(str, values)) + f" | {sum(values)} |")
    lines += ["", "Steps are primary checks against MongoDB. Probes are independent predictions on those",
              "observations. Programs are private driver checks, with one verdict covering the program.",
              "For probes only, individual deployment profiles are absent from the comparison record.",
              "Their totals reconcile against the rule evidence. The example profile comes from that evidence."]
    held = [u for s in audit["suites"] for u in s.get("uncheckedPositions", [])]
    if held:
        hashes = reference_changes.history_hashes(files["histories.sha256"])
        lines += ["", f"{len(held):,} scheduled steps received no verdict after an interruption.",
                  "Those steps contribute no credit. The following frozen exports supply their rule lists.",
                  "Each file has the SHA-256 recorded in the audited history manifest.", ""]
        for name in sorted({site["history"] for site in held}):
            lines.append(f"- [`{name}`](histories/{hashes[name]}.json)")
    headings = ((False, "No passing check"), (True, "Partial results"))
    for partial, heading in headings:
        for kind, subtitle in (("none", "no decision link"), ("direct", "direct decision"),
                               ("related", "related decision")):
            selected = sorted(key for key, row in gaps.items() if bool(row["passed"]) == partial and links[key][0] == kind)
            if not selected:
                continue
            lines += ["", f"## {heading}, {subtitle}", "",
                      "| Rule | Passed / planned | Channel | Suite and profile | Missed example | Review |",
                      "|---|---:|---|---|---|---|"]
            for key in selected:
                row = gaps[key]
                examples = row["firstUncredited"]
                where = "<br>".join(f"`{p['suite']}` / `{p['profile']}`" for p in examples.values())
                example = "<br>".join(map(location, examples.values()))
                lines.append(f"| {source(key)} | {row['passed']:,} / {row['planned']:,} | "
                             f"{'<br>'.join(examples)} | {where} | {example} | {review(key)} |")
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--revision", required=True)
    parser.add_argument("audit", type=Path)
    args = parser.parse_args()
    raw = args.audit.read_bytes()
    audit = json.loads(raw, object_pairs_hook=assertion_evidence.unique)
    print(markdown(audit, args.revision, hashlib.sha256(raw).hexdigest()))


if __name__ == "__main__":
    main()
