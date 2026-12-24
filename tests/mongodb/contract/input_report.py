"""Verify per-path input evidence from an audited release declaration inventory."""

from collections import Counter, defaultdict

from reference_findings import require
import release_idl


TYPES = frozenset(("minKey", "double", "string", "object", "array", "binData", "undefined",
                   "objectId", "bool", "date", "null", "regex", "dbPointer", "javascript",
                   "symbol", "javascriptWithScope", "int", "timestamp", "long", "decimal", "maxKey"))
ALTERNATES = {
    ("*", "$audit"): ("shared.scalar", "shared.strict_audit"),
    ("*", "$queryOptions"): ("declaration.find_omission", "declaration.find_legacy_strict"),
}


def paired(hit):
    return hit["verified"] and any(c["verified"] for c in hit.get("controls", []))


def summarize(rows):
    counts = Counter()
    for row in rows:
        counts["paths"] += 1
        counts[row["boundary"]] += 1
        if hits := row.get("rejections"):
            counts["outsideOccurrences"] += len(hits)
            counts["passedOccurrences"] += sum(site["verified"] for site in hits)
            counts["passedRejection"] += any(site["verified"] for site in hits)
            counts["allRejectionsPassed"] += all(site["verified"] for site in hits)
            counts["paired"] += any("controls" in site for site in hits)
            counts["passedPair"] += any(map(paired, hits))
        if tags := row.get("examples"):
            counts["positiveTags"] += len(tags)
            counts["passedTags"] += sum(s["verified"] for s in tags.values())
            counts["passedAllTypes"] += all(s["verified"] for s in tags.values())
    return dict(sorted(counts.items()))



def inventory(records):
    types = {r["symbol"]: r for r in records if "command" not in r}
    commands = {r["command"]: r for r in records if "command" in r}
    fields = defaultdict(list)
    for command, row in commands.items():
        for path, field in release_idl.declarations(row, types):
            fields[command, path].append(field)
    for path, field in release_idl.field_paths(types["GenericArguments"], types):
        fields["*", path].append(field)
    return fields


def validate_site(command, site, names, suites, missed):
    identity = site["history"], site["step"]
    require(identity[0] in names and site["suite"] in suites and type(identity[1]) is int and identity[1] > 0,
            "unknown input site")
    require(type(site["occurrence"]) is int and site["occurrence"] >= 0, "wrong input occurrence")
    require((command == "*" or command == site["command"]) and site["profile"], "wrong input command")
    def check(step):
        key = site["history"], step["step"]
        require(step["verified"] is (key not in missed), "input verdict mismatch")
        if key in missed:
            require(missed[key] == (site["profile"], site["command"]), "wrong failed input command")
    check(site)
    seen = {identity[1]}
    for control in site.get("controls", []):
        index = control["step"]
        require(type(index) is int and index > 0 and index not in seen, "invalid input control")
        check(control)
        seen.add(index)


def reconcile(evidence, fields, names, suites, missed):
    rows = evidence["paths"]
    require([(r["command"], r["path"]) for r in rows] == sorted(fields), "missing or repeated release path")
    for row in rows:
        key = row["command"], row["path"]
        definitions = fields[key]
        ignored = all(f.get("ignore") for f in definitions)
        unrestricted = all(f["type"] in ("Comment", "IDLAnyType") and not f.get("validator") for f in definitions)
        if ignored:
            expected = "ignored"
        elif unrestricted:
            expected = "allTypes"
        elif row.get("rejections"):
            expected = "rejection"
        elif row.get("otherDeclaration"):
            expected = "competing"
        else:
            expected = "open"
        require(row["boundary"] == expected, "wrong release boundary")
        tags = row.get("examples", {})
        require(set(tags) == (TYPES if expected == "allTypes" else set()), "missing or unexpected BSON examples")
        require(("rejections" in row) == (expected == "rejection"), "rejection outside typed path")
        require(bool(row.get("otherDeclaration")) == (key in ALTERNATES), "missing or unexpected alternate")
        for site in row.get("otherDeclaration", ()):
            require((site["rule"], site["alternate"]) == ALTERNATES[key], "wrong alternate")
        seen = set()
        for site in [*tags.values(), *row.get("otherDeclaration", []), *row.get("rejections", [])]:
            identity = site["history"], site["step"], site["occurrence"]
            require(identity not in seen, "repeated release input position")
            seen.add(identity)
            validate_site(key[0], site, names, suites, missed)
    require(evidence["totals"] == summarize(rows), "release input totals disagree")
    return evidence


def markdown(evidence):
    totals = evidence["totals"]
    lines = ["", "## Release input declarations", "",
             f"Of {totals['paths']} paths, {totals['rejection']} have a planned rejection. "
             f"At least one rejection passed on {totals['passedRejection']} paths and "
             f"all scheduled rejections passed on {totals['allRejectionsPassed']}.",
             f"There are {totals['passedOccurrences']} passing occurrences among "
             f"{totals['outsideOccurrences']} outside values with required errors. "
             "A request can contain several such values.", "",
             f"A single-field control exists for {totals['paired']} paths. "
             f"Both requests passed on {totals['passedPair']} paths. "
             "The two commands use the same history, endpoint and framing. "
             "Except for the field under test the two requests must agree. "
             "A pair establishes an observed contrast. It cannot rule out changes in server state.", "",
             f"For {totals['allTypes']} fields with no type restriction, "
             f"{totals['passedTags']} of {totals['positiveTags']} field and tag combinations passed. "
             f"{totals['ignored']} paths are ignored by their declaration. "
             f"{totals['competing']} have a competing prediction and no primary rejection. "
             "The independent checks have their own verdicts.", "",
             "### Paths missing a passing single-field pair", "",
             "| Command | No planned pair | Pair without a pass | No passing rejection |",
             "|---|---|---|---|"]
    groups = defaultdict(lambda: [[], [], []])
    for row in evidence["paths"]:
        hits = row.get("rejections", [])
        if hits and not any(map(paired, hits)):
            index = int(any("controls" in s for s in hits)) if any(s["verified"] for s in hits) else 2
            groups[row["command"]][index].append("`" + row["path"] + "`")
    for command, groups_for_command in sorted(groups.items()):
        cells = [", ".join(fields) or "—" for fields in groups_for_command]
        lines.append(f"| `{command}` | " + " | ".join(cells) + " |")
    if not groups:
        lines.append("| All matched | — | — | — |")
    lines.extend(["", "### Other boundaries", ""])
    for row in evidence["paths"]:
        if row["boundary"] == "rejection":
            continue
        name = "`" + row["command"] + "." + row["path"] + "`"
        if row["boundary"] == "allTypes":
            misses = sorted(tag for tag, site in row["examples"].items() if not site["verified"])
            note = "All 21 types passed." if not misses else "Missing passing examples for " + ", ".join(misses) + "."
        else:
            note = {"ignored": "Ignored by the declaration.", "competing": "Competing declaration.",
                    "open": "Open."}[row["boundary"]]
        lines.append("* " + name + "  " + note)
    return lines
