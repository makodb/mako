"""Prioritize first MongoDB differences with no matching independent prediction."""

import argparse
from collections import Counter, defaultdict
import hashlib
import json
from pathlib import Path

import assertion_evidence
import checkpoint_report
import reference_findings as refs
from reference_findings import require


NOTES = refs.ROOT / refs.PREFIX / "validation" / "exception-notes.json"
GROUPS = {
    "Boundary": "Numerical, type and plan boundaries",
    "State": "Command outcomes and state changes",
    "Window": "Deadlines and convergence",
    "Observer": "Driver calls and observer events",
}


def selected(index, notes):
    """Bind each note to the rules on the first differing step, separately per selection."""
    for name, note in notes.items():
        require(set(note) == {"kind", "decision", "check", "rules"} and note["kind"] in GROUPS
                and note["rules"] and note["rules"] == sorted(set(note["rules"]))
                and all(isinstance(note[k], str) and note[k].strip() for k in ("decision", "check")),
                "invalid exception note for " + name)
    counts, by_topic = checkpoint_report.first_differences(index)
    positions = defaultdict(list)
    totals = Counter()
    for title, rows in index["topics"].items():
        for row in rows:
            if row["channel"] != "step" or "earlierFailure" in row:
                continue
            second = row.get("comparison")
            if second is not None:
                require(type(second.get("matched")) is bool and second.get("rule") in index["comparisons"],
                        "invalid second verdict")
                if second["matched"]:
                    continue
            require(title in notes, "unreviewed first difference under " + title)
            require(type(row["step"]) is int and row["step"] > 0 and row["rules"] and
                    set(row["rules"]) <= set(row["positionRules"]), "unbound first difference")
            keys = set(row["rules"])
            if second:
                keys.add(second["rule"])
            require(keys <= set(notes[title]["rules"]), "new clause under " + title)
            positions[title].append(row)
            totals[notes[title]["kind"], "neither" if second else "single"] += 1
        require(len(positions.get(title, ())) == sum(by_topic[title][k] for k in ("neither", "single")),
                "incomplete topic")
    for status in ("neither", "single"):
        require(sum(totals[group, status] for group in GROUPS) == counts["first", status],
                "incomplete first differences")
    return positions, counts, totals


def markdown(index, notes, commit, files, digest):
    rows, counts, totals = selected(index, notes)
    locations = {json.loads(line.rstrip(","))["id"]: n
                 for n, line in enumerate(files["rules.json"].decode().splitlines(), 1)
                 if line.startswith('  {"id":')}
    base = refs.BLOB + commit + "/" + refs.PREFIX
    total = sum(totals.values())
    later = sum(n for (place, _), n in counts.items() if place == "later")
    lines = [
        "# First differences requiring further evidence", "",
        f"At `{commit[:10]}`, MongoDB {index['server']} differed on {index['counts']['failedSteps']:,} steps.",
        f"Of the {total + counts['first', 'second']:,} first differences, {counts['first', 'second']:,} have a matching",
        f"second prediction. The other **{total:,}** appear below in **{len(rows)} topics**.",
        f"Another {later:,} differences occurred later in those histories.",
        "All primary differences remain open. A matching second prediction can test",
        "a different part of the response. No later failure is presumed to be a consequence",
        "of the first. Private C programs have their own report.", "",
        "Each position identifies the suite, history and one-based step. A star means both",
        "predictions differed. The remaining positions had no second verdict. The links",
        "give the exact clauses and their sources. The next checks are proposals for",
        "isolating differences, independent of whether the inputs already have controls.", "",
        "| Work | Topics | Both differed | No second verdict |",
        "|---|---:|---:|---:|"]
    for kind, name in GROUPS.items():
        topics = sum(notes[t]["kind"] == kind for t in rows)
        lines.append(f"| {name} | {topics} | {totals[kind, 'neither']} | {totals[kind, 'single']} |")
    lines.append(f"| Total | {len(rows)} | {counts['first', 'neither']} | {counts['first', 'single']} |")
    for kind, name in GROUPS.items():
        titles = [t for t in rows if notes[t]["kind"] == kind]
        if not titles:
            continue
        lines.extend(["", "## " + name])
        for title in sorted(titles, key=lambda t: (-len(rows[t]), t)):
            note = notes[title]
            keys = {key for row in rows[title] for key in row["rules"]}
            keys.update(row["comparison"]["rule"] for row in rows[title] if "comparison" in row)
            links = [f"[`{key}`]({base}rules.json#L{locations[key]})" for key in sorted(keys)]
            lines.extend(["", f"### {title}", "", note["decision"], "", note["check"], "",
                          ", ".join(links), ""])
            for row in sorted(rows[title], key=lambda v: (v["suite"], v["history"], v["step"])):
                marker = "*" if "comparison" in row else ""
                lines.append(f"- `{row['suite']} / {row['history']} / {row['step']}{marker}`")
    lines.extend(["", "## Reproduction", "", f"Audit SHA-256 `{digest}`.",
                  "Run `tests/mongodb/contract/exception_report.py` with Python 3,",
                  f"`--revision {commit[:10]}` and the audit JSON path.",
                  "The [review notes](exception-notes.json) assign each active topic to one group.",
                  "A note supplies no verdict or rule credit."])
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--revision", required=True)
    parser.add_argument("audit", type=Path)
    args = parser.parse_args()
    raw = args.audit.read_bytes()
    report = json.loads(raw, object_pairs_hook=assertion_evidence.unique)
    notes = json.loads(NOTES.read_bytes(), object_pairs_hook=assertion_evidence.unique)
    commit, files = refs.revision_files(args.revision)
    index = refs.collect(report, files)
    print(markdown(index, notes, commit, files, hashlib.sha256(raw).hexdigest()))


if __name__ == "__main__":
    main()
