"""Account for normative language in the pinned driver documents, including code blocks."""

from collections import Counter
import json
import re

import driver_scope
import sources


# Review entire sources so that related unimplemented clauses cannot disappear.
KINDS = {
    "case": "The named rules exercise the stated slice. Check the audit for outcomes.",
    "partial": "The note identifies a remaining behavior or limitation alongside applicable cases.",
    "dispute": "The named rules include an independent prediction for a disputed interpretation.",
    "open": "This behavior still needs an executable specification or applicable evidence.",
    "other version": "Only a version or protocol outside the 8.0 profile is involved.",
    "design": "The text concerns API design, types, documentation or test infrastructure.",
    "context": "Definitions, explanatory material or instructions to the test author.",
}
CANDIDATES = ("modalLines", "fencedModalLines")
MARKERS = {k: k == "fencedModalLines" for k in CANDIDATES}


def unique(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate review key " + key)
        result[key] = value
    return result


def review(inventory, rules, ledger):
    """Each location in a reviewed file has one decision. It is never a new rule."""
    if type(ledger) is not dict or not ledger:
        raise ValueError("empty driver review")
    pending = set(ledger)
    result = []
    for doc in inventory:
        name = doc["source"].removeprefix("drivers/")
        positions = {i: MARKERS[k] for k in CANDIDATES for i in doc.get(k, [])}
        if len(positions) != sum(len(doc.get(k, [])) for k in CANDIDATES):
            raise ValueError("overlapping inventory markers " + name)
        if not positions:
            continue
        groups = []
        if name in ledger:
            pending.remove(name)
            if type(ledger[name]) is not list:
                raise ValueError("expected review list for " + name)
            seen = set()
            for item in ledger[name]:
                if type(item) is not dict or item.keys() != {"lines", "status", "rules", "note"}:
                    raise ValueError("malformed review for " + name)
                lines, keys = item["lines"], item["rules"]
                state, note = item["status"], item["note"]
                if (type(lines) is not list or not lines or any(type(n) is not int or n not in positions for n in lines)
                        or sorted(set(lines)) != lines or seen.intersection(lines)):
                    raise ValueError("invalid or duplicate review locations in " + name)
                if (type(keys) is not list or any(type(k) is not str or k not in rules for k in keys)
                        or len(set(keys)) != len(keys)):
                    raise ValueError("unknown or repeated rule in " + name)
                if (type(state) is not str or state not in KINDS
                        or type(note) is not str or note.strip() != note or len(note) < 20
                        or re.search(r"[|\r\n]", note)
                        or state in ("case", "partial", "dispute") and not keys):
                    raise ValueError("incomplete driver review in " + name)
                if state == "dispute" and not any("publishedAgainst" in rules[k] for k in keys):
                    raise ValueError("missing independent rule in " + name)
                seen.update(lines)
                groups.append(item)
            if seen != positions.keys():
                raise ValueError(f"missing review locations in {name} {sorted(positions.keys() - seen)}")
        result.append({"source": name, "kind": doc["kind"], "lines": sorted(positions),
                       "fenced": [i for i in sorted(positions) if positions[i]],
                       "groups": sorted(groups, key=lambda row: row["lines"][0])})
    if pending:
        raise ValueError("unrecognized review documents " + str(sorted(pending)))
    return result


def load(rules):
    ledger = json.loads((sources.SPEC / "driver-review.json").read_text(), object_pairs_hook=unique)
    return review(sources.rows("driver_scope"), rules, ledger)


def counts(rows):
    stats = Counter()
    groups = Counter()
    for doc in rows:
        for entry in doc["groups"]:
            stats[entry["status"]] += len(entry["lines"])
            groups[entry["status"]] += 1
    return {"files": len(rows), "reviewed": sum(bool(d["groups"]) for d in rows),
            "total": sum(len(d["lines"]) for d in rows), "fenced": sum(len(d["fenced"]) for d in rows),
            "classified": sum(stats.values()), "status": {k: stats[k] for k in KINDS},
            "entries": sum(groups.values()), "byEntry": {k: groups[k] for k in KINDS}}


def summary(data):
    yield "### Driver requirement review"
    yield ""
    yield (f"The [line review](driver-review.md) accounts for {data['classified']:,} of {data['total']:,} "
           f"candidate lines in {data['reviewed']} of {data['files']} documents containing these terms. "
           f"The total includes {data['fenced']} lines in code blocks. "
           "A line can contain more than one requirement or just part of one. "
           "Review status is separate from execution and pass rates.")
    groups = data["byEntry"]
    yield (f"Of {data['entries']:,} review entries, {groups['open']} are open, "
           f"{groups['partial']} are partial and {groups['dispute']} record a dispute. "
           "See the [source breakdown](driver-review.md#review-queue) for the individual decisions.")
    yield ""


def link(source, positions):
    url = f"https://github.com/mongodb/specifications/blob/{driver_scope.REVISION}/source/{source}"
    ranges = []
    for n in positions:
        if not ranges or n > ranges[-1][1] + 1:
            ranges.append([n, n])
        else:
            ranges[-1][1] = n
    return ", ".join(f"[{a}]({url}#L{a})" if a == b else f"[{a}–{b}]({url}#L{a}-L{b})" for a, b in ranges)


def markdown(rows):
    stats = counts(rows)
    yield "# Driver requirement review"
    yield ""
    yield (f"The [ledger](driver-review.json) groups {stats['classified']:,} of {stats['total']:,} "
           f"candidate lines in {stats['reviewed']} of {stats['files']} documents into {stats['entries']:,} "
           "review entries. Each entry covers related lines in one "
           "[pinned driver source](README.md#driver-specification-sources). "
           "Entries vary in scope and can overlap across documents. Requirements without uppercase "
           "terms are outside this index.")
    yield ""
    yield (f"The [scanner](../../../tests/mongodb/contract/driver_scope.py) includes {stats['fenced']} "
           "lines in code blocks. It excludes headings and change logs. A complete document review here "
           "means every candidate has a disposition. It cannot establish conformance.")
    yield ""
    yield "| Status | Entries | Lines | Meaning |"
    yield "|---|---:|---:|---|"
    for k, note in KINDS.items():
        yield f"| {k} | {stats['byEntry'][k]:,} | {stats['status'][k]:,} | {note} |"
    yield ""
    yield ("The rules link these observations to the [registry](rules.json). Consult the "
           "[reference audit](validation/README.md) at its stated revision for measured outcomes. "
           "Regenerate with `bash scripts/test_mongodb.sh driver-review`.")
    yield ""
    yield "## Review queue"
    yield ""
    yield ("Open, partial and disputed counts refer to entries. Follow each review link for "
           "the scope of the outstanding work and links to the original lines.")
    yield ""
    yield "| Source | Kind | Lines | In code | Reviewed lines | Entries | Open | Partial | Disputed |"
    yield "|---|---|---:|---:|---:|---:|---:|---:|---:|"
    def order(doc):
        by_entry = counts([doc])["byEntry"]
        return bool(doc["groups"]), -by_entry["open"], -by_entry["partial"], -by_entry["dispute"], doc["source"]

    for doc in sorted(rows, key=order):
        name = doc["source"]
        url = f"https://github.com/mongodb/specifications/blob/{driver_scope.REVISION}/source/{name}"
        n = len(doc["lines"])
        by_entry = counts([doc])["byEntry"]
        anchor = re.sub(r"[^a-z0-9_-]", "", name.lower())
        review_link = f"[{len(doc['groups'])}](#{anchor})" if doc["groups"] else "0"
        yield (f"| [{name}]({url}) | {doc['kind']} | {n} | {len(doc['fenced'])} | "
               f"{n if doc['groups'] else 0} | {review_link} | {by_entry['open']} | "
               f"{by_entry['partial']} | {by_entry['dispute']} |")
    for doc in rows:
        if not doc["groups"]:
            continue
        yield ""
        yield "## " + doc["source"]
        yield ""
        yield "| Source lines | Status | Interpretation and scope | Rules |"
        yield "|---|---|---|---|"
        for row in doc["groups"]:
            refs = link(doc["source"], row["lines"])
            names = ", ".join(f"`{k}`" for k in row["rules"]) or "—"
            yield f"| {refs} | {row['status']} | {row['note']} | {names} |"


def render(rows):
    return "\n".join(markdown(rows))
