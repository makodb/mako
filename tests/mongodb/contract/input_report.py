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


# A well-typed value is still inadmissible on these public request paths.
# The two rules cover the typed rejection and the ordinary operation.
RESTRICTIONS = {
    ("applyOps", "preCondition"): ("removed", "replay.invalid", "replay.upsert"),
    **{("applyOps", key): ("transaction-metadata", "replay.reserved", "replay.omitted")
       for key in ("count", "partialTxn", "prepare")},
    ("create", "temp"): ("internal-create", "declaration.invalid", "declaration.base"),
    ("create", "encryptedFields.eccCollection"): ("retired-cache", "qe.removed", "qe.create"),
    **{(cmd, cmd + suffix + key): ("parent-required", "declaration.session_child", "declaration.session_parent")
       for cmd, suffix in (("endSessions", "[]."), ("killSessions", "[]."),
                           ("killAllSessionsByPattern", "[].lsid."))
       for key in ("txnNumber", "txnUUID")},
}


def removed_fields(path):
    if path.endswith(".txnNumber"):
        return [path, path.removesuffix("txnNumber") + "txnUUID"]
    return [path]


def check_restriction(command, path, hit, missed):
    proof = hit["omission"]
    category, typed, success = RESTRICTIONS[command, path]
    require(set(proof) == {"reason", "typedRule", "ordinaryRule", "removed", "typed", "ordinary", "complete"}
            and proof["reason"] == category and proof["typedRule"] == typed and proof["ordinaryRule"] == success
            and proof["removed"] == removed_fields(path), "incorrect omission evidence")
    require(len(proof["typed"]) == (2 if category == "internal-create" else 1),
            "incomplete typed restriction")
    previous = hit["step"]
    for item in (*proof["typed"], proof["ordinary"]):
        require(set(item) == {"step", "verified"} and type(item["step"]) is int and item["step"] > previous,
                "wrong omission order")
        previous = item["step"]
        key = hit["history"], previous
        require(item["verified"] is (key not in missed)
                and missed.get(key, (hit["profile"], command)) == (hit["profile"], command),
                "wrong omission verdict")
    require(proof["complete"] is all(name != hit["history"] for name, _ in missed),
            "omission history verdict mismatch")


def paired(hit):
    return hit["verified"] and any(c["verified"] for c in hit.get("controls", []))


def scheduled(hit):
    return hit["verified"] and any(c["verified"] and c["complete"] for c in hit.get("scheduledControls", []))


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
            if any("omission" in site for site in hits):
                counts["restricted"] += 1
                counts["passedOmission"] += any(site.get("omission", {}).get("complete", False) for site in hits)
            if any("scheduledControls" in site for site in hits):
                counts["scheduled"] += 1
                counts["passedScheduled"] += any(map(scheduled, hits))
                counts["additionalScheduled"] += any(map(scheduled, hits)) and not any(map(paired, hits))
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
        require(set(control) == {"step", "verified"}, "synchronous control has schedule")
        seen.add(index)
    for control in site.get("scheduledControls", []):
        index, submitted = control["step"], control["submitted"]
        require(set(control) == {"schedule", "complete", "submitted", "step", "verified"}
                and type(index) is int and type(submitted) is int and site["step"] < submitted <= index
                and index not in seen, "invalid scheduled control")
        if control["schedule"] == "feed":
            require(site["profile"] == "compute" and command == "aggregate" and submitted == index,
                    "wrong compute control")
        else:
            require(control["schedule"] == "overlap" and submitted < index and (
                command == "reshardCollection" and site["profile"] in ("router", "preset-router")
                or command == "moveCollection" and site["profile"] == "two-shards"), "wrong concurrent control")
        check(control)
        require(control["complete"] is all(name != site["history"] for name, _ in missed),
                "scheduled history verdict mismatch")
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
        restricted = key in RESTRICTIONS
        proofs = [site for site in row.get("rejections", []) if "omission" in site]
        require(len(proofs) == int(restricted), "missing or unexpected omission evidence")
        if restricted:
            require(not any("controls" in site or "scheduledControls" in site for site in row["rejections"]),
                    "restricted input given positive credit")
            check_restriction(*key, proofs[0], missed)
        seen = set()
        for site in [*tags.values(), *row.get("otherDeclaration", []), *row.get("rejections", [])]:
            require("omission" not in site or site in proofs, "omission outside rejection")
            identity = site["history"], site["step"], site["occurrence"]
            require(identity not in seen, "repeated release input position")
            seen.add(identity)
            if "scheduledControls" in site or "controls" in site:
                require(expected == "rejection" and site in row["rejections"]
                        and all(site.get(k, True) for k in ("controls", "scheduledControls")), "unexpected control")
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
    if totals.get("scheduled"):
        lines.extend(["", "### Separately scheduled controls", "",
                      f"Of {totals['scheduled']} paths with a writer or an overlapping operation, "
                      f"{totals['passedScheduled']} passed in a complete history. "
                      f"These cover {totals['additionalScheduled']} paths without a passing synchronous pair above.",
                      "A feed supplies a private stream only to the valid request. "
                      "An overlapping command starts on a second connection after the rejection "
                      "and before the intervening reads or writes. Each changes just the named request field. "
                      "Credit requires every primary step in the history to pass.", "",
                      "| Command | Path | Schedule | History | Error | Submit | Reply | All passed |",
                      "|---|---|---|---|---:|---:|---:|---|"])
        for row in evidence["paths"]:
            for hit in row.get("rejections", []):
                for control in hit.get("scheduledControls", []):
                    passed = "yes" if control["complete"] else "no"
                    lines.append(f"| `{row['command']}` | `{row['path']}` | {control['schedule']} | "
                                 f"`{hit['history']}` | {hit['step']} | {control['submitted']} | "
                                 f"{control['step']} | {passed} |")
    if totals.get("restricted"):
        lines.extend(["", "### Fields excluded from ordinary requests", "",
                      f"Of {totals['restricted']} restricted paths, {totals['passedOmission']} passed a "
                      "complete history with rejection of both malformed and correctly typed arguments, "
                      "then success after omission. Each history checks intervening state. "
                      "For a numbered child session, removing both the number and UUID restores its parent. "
                      "These paths have no positive credit for the supplied field.", "",
                      "| Command | Field | Reason | History | Malformed | Typed | Omitted | All passed |",
                      "|---|---|---|---|---:|---:|---:|---|"])
        for row in evidence["paths"]:
            for hit in row.get("rejections", []):
                if proof := hit.get("omission"):
                    typed = ", ".join(str(s["step"]) for s in proof["typed"])
                    passed = "yes" if proof["complete"] else "no"
                    lines.append(f"| `{row['command']}` | `{row['path']}` | {proof['reason']} | "
                                 f"`{hit['history']}` | {hit['step']} | {typed} | "
                                 f"{proof['ordinary']['step']} | {passed} |")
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
