"""Bind the bounded reply contracts to explicit, successful OP_MSG predicates."""

from collections import Counter, defaultdict

import matrix
import reply_observations
from mongo80 import reply_scope


def index(cases):
    rows = {}
    for case in cases:
        if (case.source not in ("generic", "command", "manual") or case.status not in ("conditional", "forbidden")
                or not (case.rule and case.limit and case.condition and case.commands and case.paths)):
            raise ValueError("invalid reply scope")
        if case.required_at is not None and (case.source == "manual"
                or case.source == "generic" and case.status != "conditional"
                or type(case.required_at) is not tuple or len(case.required_at) != 2
                or not all(type(value) is str and value for value in case.required_at)
                or case.source == "command" and case.commands != (case.required_at[0],)):
            raise ValueError("invalid required reply witness")
        owners = ("*",) if case.source == "generic" else case.commands
        for owner in owners:
            for path in case.paths:
                key = (case.source, owner, path)
                if key in rows:
                    raise ValueError(f"duplicate reply scope {key}")
                rows[key] = case
    return rows


def segments(path):
    return tuple(path.replace("[]", ".[]").split("."))


def bind(entries, requests, generic, mention, *, complete):
    scopes = index(reply_scope.CASES)
    remaining = set(scopes)
    totals = Counter()
    controls = set()
    live = Counter()

    def review(source, command, item):
        status = item["status"]
        path = item["path"]
        key = (source, command, path)
        case = scopes.get(key)
        if status == "required" and not case:
            return
        positive = None
        if case and case.required_at:
            # A positive site leaves other conditional or omission checks in force.
            owner, rule = case.required_at
            if status != "required":
                raise ValueError(f"missing required reply {key}")
            for step, site in requests.get(owner, ()):
                if (rule in step.rules and matrix.outcome(step.expect) == "ok"
                        and mention(step.expect, segments(path)) == "required"):
                    positive = {"command": owner, "rule": rule, "witness": site}
                    break
            if not positive:
                raise ValueError(f"no required witness for {owner}.{path} with {rule}")
            controls.add(rule)
            status = case.status
        elif status == "required":
            raise ValueError(f"positive reply needs updated scope {key}")
        if not case or status != case.status or key not in remaining:
            raise ValueError(f"review reply scope {key} ({status})")
        remaining.remove(key)
        sites = {}
        for name in case.commands if source == "generic" else (command,):
            for step, site in requests[name]:
                if (case.rule in step.rules and matrix.outcome(step.expect) == "ok"
                        and mention(step.expect, segments(path)) == status):
                    sites[name] = site
                    break
            else:
                raise ValueError(f"no {status} witness for {name}.{path} with {case.rule}")
        item["scope"] = {"condition": case.condition, "limit": case.limit, "rule": case.rule,
                         "witnesses": sites}
        controls.add(case.rule)
        if positive:
            item["scope"]["requiredAt"] = positive
        totals["mixed" if positive else status] += 1
        if status == "conditional":
            live[source] += item["observations"][status]

    for item in generic:
        review("generic", "*", item)
    for name, entry in entries.items():
        parents = {}
        for row in entry.get("release", {}).get("replies", []):
            if row["status"] == "excluded":
                # The parent is the only predicate. Never create an observation
                # merely because the release also declares one of its children.
                parent = row["excludedBy"]["path"]
                if parent not in parents or not row["path"].startswith((parent + ".", parent + "[].")) or row["occurrences"]:
                    raise ValueError(f"no applicable parent for {name}.{row['path']}")
                row["scope"] = {"excludedBy": parent, "rule": parents[parent]}
                totals["excluded"] += 1
            else:
                review("command", name, row)
                if row["status"] == "forbidden":
                    parents[row["path"]] = row["scope"]["rule"]
        for field in entry["fields"]:
            for row in field.get("replyBindings", ()):
                review("manual", row["command"], row)
    if complete and remaining:
        raise ValueError(f"missing reviewed reply paths {sorted(remaining)}")
    if complete:
        selected = Counter(reply_observations.CANDIDATES[step.command][path]
                           for group in requests.values() for step, _ in group
                           for path in reply_observations.selected(step))
        if selected != live:
            raise ValueError(f"conditional observation selection changed {selected} vs {live}")
    return {"paths": dict(sorted(totals.items())), "rules": len(controls),
            "conditionalChecks": dict(sorted(live.items()))}
