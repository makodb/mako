"""Compare failure locations across two independently checked reference audits."""

import argparse
from collections import Counter, defaultdict
from dataclasses import dataclass
import hashlib
import json
from pathlib import Path
import re

import assertion_evidence
import reference_findings as refs
from reference_findings import require


@dataclass
class Snapshot:
    revision: str
    digest: str
    identities: dict
    histories: dict
    locations: dict
    withheld: set


def history_hashes(data):
    rows = {}
    for line in data.decode().splitlines():
        digest, _, name = line.partition("  ")
        require(name and name not in rows and re.fullmatch("[a-f0-9]{64}", digest), "invalid history manifest")
        rows[name] = digest
    return rows


def positions(index):
    # Each private failure applies to one program even if individual calls are also reported.
    result = {}
    for title, items in index["topics"].items():
        for item in items:
            step = item["step"] if item["channel"] == "step" else None
            key = (item["suite"], item["history"], step)
            require(key not in result, "repeated failure location")
            result[key] = title
    counts = Counter(step is None for _, _, step in result)
    require(counts[False] == index["counts"]["failedSteps"]
            and counts[True] == index["counts"]["failedPrograms"], "failure locations do not balance")
    return result


def load(path, revision):
    raw = path.read_bytes()
    audit = json.loads(raw, object_pairs_hook=assertion_evidence.unique)
    commit, files = refs.revision_files(revision)
    index = refs.collect(audit, files)
    locations = positions(index)
    missing = {(s["suite"], item["history"], item["step"]) for s in audit["suites"]
               for item in s.get("uncheckedPositions", [])}
    require(not missing.intersection(locations) and len(missing) == index["counts"].get("unchecked", 0),
            "unaccounted unchecked positions")
    identities = {key: audit[key] for key in ("server", "libmongoc", "executables")}
    return Snapshot(commit, hashlib.sha256(raw).hexdigest(), identities,
                    history_hashes(files["histories.sha256"]), locations, missing)


def compare(before, after):
    for key in ("server", "libmongoc"):
        require(before.identities[key] == after.identities[key], "release changed")
    for key in ("binarySHA256", "routerBinarySHA256"):
        require(before.identities["executables"][key] == after.identities["executables"][key],
                "server binary changed")
    left, right = before.histories, after.histories
    common = left.keys() & right.keys()
    unchanged = {key for key in common if left[key] == right[key]}
    totals = dict(same=len(unchanged), edited=len(common - unchanged),
                  added=len(right.keys() - common), dropped=len(left.keys() - common))
    outcomes = defaultdict(Counter)
    for key in before.locations.keys() | after.locations.keys():
        _, history, step = key
        require((key not in before.locations or history in left)
                and (key not in after.locations or history in right), "unbound failure location")
        unit = "program" if step is None else "step"
        if history in unchanged:
            if key in before.locations and key in after.locations:
                label = "repeated"
            elif key in after.locations:
                label = "previously unchecked" if key in before.withheld else "new location"
            else:
                label = "now unchecked" if key in after.withheld else "prior location"
            outcomes[unit, label][after.locations.get(key, before.locations.get(key))] += 1
        else:
            if key in before.locations:
                label = "prior edit" if history in common else "removed"
                outcomes[unit, label][before.locations[key]] += 1
            if key in after.locations:
                label = "current edit" if history in common else "added"
                outcomes[unit, label][after.locations[key]] += 1
    return totals, outcomes


def markdown(before, after):
    counts, groups = compare(before, after)
    old, new = (item.identities["executables"] for item in (before, after))
    changed = ", ".join(f"`{key}`" for key in sorted(old.keys() | new.keys()) if old.get(key) != new.get(key))
    lines = ["# Changes in reference comparisons", "",
             "| Revision | Histories | Audit SHA-256 |", "|---|---:|---|"]
    for item in before, after:
        lines.append(f"| `{item.revision[:10]}` | {len(item.histories):,} | `{item.digest}` |")
    lines += ["", f"The manifests have {counts['same']:,} names with identical hashes, "
              f"{counts['edited']:,} with changed hashes,",
              f"{counts['added']:,} added and {counts['dropped']:,} removed. The server and router digests and libmongoc",
              "release agree. The harness, scheduling and live state may differ.",
              f"Changed executable digests include {changed}." if changed else "All recorded executable digests agree.", "",
              "## Where the differences occurred", "",
              "A location is a suite and history name, plus the step number for MongoDB.",
              "A private C program counts once. A repeat means the same location on an",
              "identical history failed both times. Its cause or observed value may differ.",
              "A missing failure does not establish that the location passed. For example,",
              "a history can move between suites. Withheld positions get no passing credit.", "",
              "| Failure location | Earlier steps | Later steps | Earlier C programs | Later C programs |",
              "|---|---:|---:|---:|---:|"]
    categories = [
        ("Same history and position", "repeated", "repeated"),
        ("Same history, only one audit reports the difference", "prior location", "new location"),
        ("Same history, no verdict on the other run", "now unchecked", "previously unchecked"),
        ("Edited history", "prior edit", "current edit"),
        ("Removed or added history", "removed", "added")]
    total = Counter()
    for title, left, right in categories:
        amounts = [sum(groups[unit, key].values()) for unit in ("step", "program") for key in (left, right)]
        total.update(dict(enumerate(amounts)))
        lines.append("| " + title + " | " + " | ".join(f"{v:,}" for v in amounts) + " |")
    actual = [sum((step is None) == private for _, _, step in run.locations)
              for private in (False, True) for run in (before, after)]
    require([total[i] for i in range(4)] == actual, "failure totals differ")
    lines.append("| Total | " + " | ".join(f"{n:,}" for n in actual) + " |")
    lines += ["", "## Topics on identical histories with a failure in just one audit", "",
              "These counts include differences opposite a withheld position. The table",
              "above counts such cases separately.", "",
              "| Topic | Earlier steps only | Later steps only | Earlier C only | Later C only |",
              "|---|---:|---:|---:|---:|"]
    topics = [groups[unit, label] + groups[unit, missing]
              for unit in ("step", "program") for label, missing in (
                  ("prior location", "now unchecked"), ("new location", "previously unchecked"))]
    for title in sorted(set().union(*topics)):
        lines.append("| " + title + " | " + " | ".join(str(c[title]) for c in topics) + " |")
    if not any(topics):
        lines.append("| None | 0 | 0 | 0 | 0 |")
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("earlier_revision")
    parser.add_argument("earlier_audit", type=Path)
    parser.add_argument("later_revision")
    parser.add_argument("later_audit", type=Path)
    args = parser.parse_args()
    print(markdown(load(args.earlier_audit, args.earlier_revision), load(args.later_audit, args.later_revision)))


if __name__ == "__main__":
    main()
