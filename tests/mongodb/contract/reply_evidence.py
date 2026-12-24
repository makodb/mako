"""Join reply obligations to confirmed OP_MSG steps without crediting absent children."""

from collections import Counter, defaultdict

import declaration_coverage as declarations
import manual_results
import matrix
import reply_coverage
from mongo80 import reply_scope


def positions(requests, command, path, status, *, rule=None, generic=False):
    """Credit only the named condition, on the selected command and response path."""
    rows = requests[command] if command != "*" else (pair for group in requests.values() for pair in group)
    segments = reply_coverage.segments(path)
    planned = passed = 0
    first = None
    for step, site in rows:
        if generic and path == "readOnly" and step.command == "hello":
            continue
        if rule and rule not in step.rules:
            continue
        if declarations.mention(step.expect, segments) != status or matrix.outcome(step.expect) != "ok":
            continue
        planned += 1
        if site["verified"]:
            passed += 1
            if first is None:
                first = {k: site[k] for k in ("suite", "history", "profile", "step")}
    if not planned:
        raise ValueError(f"missing {status} predicate for {command}.{path}")
    return {"planned": planned, "passed": passed, **({"example": first} if first else {})}


def collect(types, records, manual, requests, pages):
    """Use the same reviewed declarations and parent links as the offline matrix."""
    for command, entry in manual.items():
        reply = records[command].get("reply")
        fields = declarations.field_paths(types[reply], types) if reply else ()
        entry["release"] = {"replies": list(declarations.replies(fields, requests[command]))}
    all_requests = [pair for group in requests.values() for pair in group]
    generic = list(declarations.replies(declarations.field_paths(types["GenericReplyFields"], types),
                                        all_requests, generic=True))
    manual_results.bind(manual, requests, declarations.mention)
    reply_coverage.bind(manual, requests, generic, declarations.mention, complete=True)
    cases = reply_coverage.index(reply_scope.CASES)
    totals = defaultdict(Counter)
    controls = {}

    def record(source, command, row):
        family = {"command": "releaseReplies", "manual": "manualResults", "generic": "genericReplies"}[source]
        counts = totals[family]
        counts["total"] += 1
        path, status = row["path"], row["status"]
        key = source, command, path
        if status == "excluded":
            # A parent can be omitted without ever observing the shape of a child.
            parent = controls[source, command, row["scope"]["excludedBy"]]
            if row["occurrences"] or parent["status"] != declarations.ABSENT:
                raise ValueError(f"invalid excluded child {key}")
            parent.setdefault("excludedChildren", []).append(path)
            counts["excludedByParent"] += 1
            return
        common = source == "generic"
        if status == declarations.PRESENT:
            counts["plannedPositive"] += 1
            required = positions(requests, command, path, status, generic=common)
            counts["passedPositive" if required["passed"] else "missedPositive"] += 1
            if not required["passed"] and not common:
                pages[command].setdefault("missedPositive", {}).setdefault(family, []).append(path)
        if key not in cases:
            if status != declarations.PRESENT:
                raise ValueError(f"missing reply condition {key}")
            return
        case = cases[key]
        hits = {name: positions(requests, name, path, case.status, rule=case.rule, generic=common)
                for name in case.commands if common or name == command}
        if not hits or key in controls:
            raise ValueError(f"invalid named reply condition {key}")
        details = {"source": source, "command": command, "path": path, "rule": case.rule,
                   "status": case.status, "positions": hits}
        controls[key] = details
        if case.required_at:
            name, rule = case.required_at
            details["requiredAt"] = {"command": name, "rule": rule, **positions(
                requests, name, path, declarations.PRESENT, rule=rule, generic=common)}
        else:
            label = "Conditional" if status == declarations.SOMETIMES else "Omission"
            counts[("passed" if all(hit["passed"] for hit in hits.values()) else "missed") + label] += 1

    for row in generic:
        record("generic", "*", row)
    for name, entry in manual.items():
        for row in entry["release"]["replies"]:
            record("command", name, row)
        for field in entry["fields"]:
            for row in field.get("replyBindings", ()):
                record("manual", row["command"], row)
    if controls.keys() != cases.keys():
        raise ValueError("incomplete reply condition evidence")
    return dict(totals), [controls[key] for key in sorted(controls)]
