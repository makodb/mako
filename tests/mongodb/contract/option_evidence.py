"""Evidence for individual manual option cells and same-history contrasts.

Pairing is a property of the symbolic requests. No field of a target
response can select an option, a control, or a predicted rejection.
"""

from collections import defaultdict

import contract_export
import matrix
from mongo80 import fields, legacy_hello, operator_trials, prepared, search_option_pairs, search_service, shard_analysis
from mongo80 import bson_types, certificates, dynamic_option_pairs, voters
from mongo80 import ddl_backup, replica, reshard_recovery, rotation_bson
from mongo80.terms import BsonLimit, Code, Contains, Number, OneOf, ProcessExit, Step, same_pattern


def same(left, right):
    """Keep BSON order, signed zero, NaN bits and integer widths."""
    return left is right or (type(left) is type(right) and
                             contract_export.canonical(contract_export.term(left)) ==
                             contract_export.canonical(contract_export.term(right)))


def only_change(left, right, path):
    """Both requests must supply the same path, at exactly one differing position."""
    if path.startswith("<"):
        return False  # Dynamic names and merged selectors have no single field.
    key, _, rest = path.partition(".")
    array = key.endswith("[]")
    key = key.removesuffix("[]")
    if type(left) is not dict or type(right) is not dict or key not in left or tuple(left) != tuple(right):
        return False
    if any(not same(left[k], right[k]) for k in left if k != key):
        return False
    a, b = left[key], right[key]
    if array:
        # The manual permits a single document in place of the hints array.
        if key == "indexHints" and type(a) is dict and type(b) is dict:
            return only_change(a, b, rest)
        if type(a) is not list or type(b) is not list or len(a) != len(b):
            return False
        different = [(x, y) for x, y in zip(a, b) if not same(x, y)]
        if len(different) != 1:
            return False
        a, b = different[0]
    return only_change(a, b, rest) if rest else not same(a, b)


def pairs(tests):
    """Only plain, synchronous exchanges with the same framing and endpoint."""
    groups = defaultdict(lambda: ([], []))
    for step, site, keys in tests:
        if type(step) is search_service.Exchange:
            # The fresh histories isolate a server type error from a service
            # error. Never mix ordinary exchanges with other scripted traffic.
            if not {search_option_pairs.CONTROL, search_option_pairs.LOCAL,
                    search_option_pairs.FORWARDED}.intersection(step.rules):
                continue
        elif type(step) is reshard_recovery.Controlled:
            # Both requests go to the router with the same coordinator
            # paused. The fixture wait is outside the command body.
            if (site["history"] != ddl_backup.NAME or site["profile"] != replica.VOTERS
                    or not any(same_pattern(step, ddl_backup.flush(lock)) for lock in (False, True))):
                continue
        elif type(step) is voters.MemberStep:
            if (step.command != "setIndexCommitQuorum" or step.via != "primary"
                    or step.member_event or step.fresh_client):
                continue
        elif type(step) not in (Step, operator_trials.Rejection):
            continue
        if step.reopen_before or step.start_before or step.pending is not None:
            continue
        if type(step.expect) is OneOf:
            # The manual permits a Boolean status. Both alternatives
            # require success and explicitly exclude write errors.
            if (step.command != certificates.COMMAND or "cert.message" not in step.rules
                    or not same_pattern(step.expect, certificates.status(True))):
                continue
        elif type(step.expect) not in (Contains, ProcessExit):
            continue
        kind = matrix.outcome(step.expect)
        if kind not in ("ok", "error", "exit"):
            continue
        if kind == "ok" and type(step.expect) is Contains:
            reply = step.expect.fields
            if ("writeErrors" in reply or "writeConcernError" in reply or
                    reply.get("nErrors", 0) not in (0, Number(0), Number(0, True))):
                continue
        context = (site.get("suite"), site["profile"], site["history"], step.sequence, step.flags,
                   step.on_member, type(step) is search_service.Exchange, type(step) is voters.MemberStep,
                   type(step) is reshard_recovery.Controlled)
        groups[context][kind == "error"].append((step, site, keys))
    for controls, failures in groups.values():
        for good, a, present in controls:
            for bad, b, supplied in failures:
                # Prefer the narrowest manual path. A differing nested option
                # does not also count as a test of every containing document.
                for path in sorted(present & supplied, key=lambda p: (-p.count("."), p)):
                    if bad.invalid_type is not None and bad.invalid_type != path:
                        continue
                    if (only_change(good.request, bad.request, path)
                            or path.startswith("<") and dynamic_option_pairs.pair(path, good, bad)):
                        role = "typePair" if bad.invalid_type else "valuePair"
                        if type(good.expect) is ProcessExit:
                            if good.command != "shutdown" or not bad.invalid_type or good.expect.status != 0:
                                continue
                            role = "exitPair"
                        if type(bad) is search_service.Exchange:
                            if not good.peer or search_option_pairs.CONTROL not in good.rules:
                                raise ValueError("expected a scripted search control")
                            if bad.peer:
                                role = "forwardedPair"
                        yield path, role, a, b
                        break


def planned(manual, plans):
    """Return only structural witnesses. No site here has a target verdict."""
    sites = defaultdict(list)
    for plan in plans:
        for i, step in enumerate(plan.steps, 1):
            if (step.command not in manual or "api" in step.request or step.command == prepared.SETUP
                    or type(step) in (legacy_hello.Greeting, shard_analysis.Analyze)):
                continue
            sites[step.command].append((step, {"profile": plan.profile, "history": plan.name, "step": i}))
    return collect(manual, sites, audited=False)


def positive(row, role, site, request):
    record(row, role, site)
    if row["type"].lower() not in ("any", "bson type"):
        return
    value, = fields.values(request, row["path"])
    # Request values here are literals. Keep widths and Boolean distinct
    # and fail on an unreviewed symbolic input instead of guessing a type.
    if ((type(value) not in bson_types.TYPES and type(value) not in (Code, BsonLimit))
            or type(value) is int and not -(1 << 31) <= value < (1 << 31)):
        raise ValueError("unclassified unrestricted BSON value")
    kind = bson_types.name(value)
    label = {"int": "int32", "long": "int64"}.get(kind, kind)
    record(row.setdefault("bsonTypes", {}), label, site)


def collect(manual, sites, *, audited=True):
    """Credit a matched pair only if both steps passed every scheduled copy."""
    records = {}
    for command, item in manual.items():
        paths = {}
        for cell in item["fields"]:
            if cell["role"] != "option":
                continue
            path = cell["path"]
            label = cell.get("effectiveType", cell["typeLabel"])
            row = paths.setdefault(path, {"command": command, "path": path, "type": label, "cells": []})
            if row["type"] != label:
                raise ValueError(f"conflicting type labels for {command}.{path}")
            source = cell.get("source", f"manual/reference/command/{command}.txt")
            row["cells"].append(f"{source}#L{cell['line']}")
            records[command, path] = row
        if not paths:
            continue
        tests = []
        for step, site in sites.get(command, ()):
            if step.command != command or (audited and type(site.get("verified")) is not bool):
                raise ValueError("inconsistent option evidence")
            present = {path for path in paths if not fields.omitted_find_document(step, path)
                       and fields.values(step.request, path) and not rotation_bson.generic_only(step, path)}
            if not present:
                continue
            kind = matrix.outcome(step.expect)
            for path in sorted(present):
                types = [fields.compatible(paths[path]["type"], v) for v in fields.values(step.request, path)]
                if path == step.invalid_type:
                    if kind != "error" or types != [False]:
                        raise ValueError(f"mistyped occurrence without a rejection for {command}.{path}")
                    forwarded = type(step) is search_service.Exchange and bool(step.peer)
                    if type(step) is search_service.Exchange:
                        if (forwarded != (search_option_pairs.FORWARDED in step.rules)
                                or forwarded != (path in search_option_pairs.REMOTE.get(command, ()))
                                or not forwarded and search_option_pairs.LOCAL not in step.rules):
                            raise ValueError("incorrect search validation boundary")
                    record(paths[path], "forwardedType" if forwarded else "invalidType", site)
                elif any(result is not True for result in types):
                    raise ValueError(f"unmarked invalid option for {command}.{path}")
                elif kind == "ok":
                    positive(paths[path], "accepted", site, step.request)
                elif kind == "exit" and command == "shutdown" and step.expect.status == 0:
                    positive(paths[path], "cleanExit", site, step.request)
                elif kind == "error":
                    record(paths[path], "typedOnError", site)
            tests.append((step, site, present))
        for path, role, control, failure in pairs(tests):
            record(paths[path], role, failure, control)
    rows = [records[k] for k in sorted(records)]
    totals = {}
    roles = ["accepted", "typedOnError", "invalidType", "typePair", "valuePair"]
    if any("forwardedType" in row or "forwardedPair" in row for row in rows):
        roles.extend(("forwardedType", "forwardedPair"))
    if any("cleanExit" in row or "exitPair" in row for row in rows):
        roles.extend(("cleanExit", "exitPair"))
    for role in roles:
        entries = [row[role] for row in rows if role in row]
        totals[role] = {"planned": len(entries)}
        if audited:
            totals[role]["passed"] = sum(e["passed"] > 0 for e in entries)
    for status in (("planned", "passed") if audited else ("planned",)):
        totals.setdefault("paired", {})[status] = sum(
            any(row.get(role, {}).get(status) for role in ("typePair", "valuePair")) for row in rows)
    result = {"cells": sum(len(row["cells"]) for row in rows), "distinct": len(rows),
              "totals": totals, "options": rows}
    unrestricted = [r for r in rows if r["type"].lower() in ("any", "bson type")]
    if unrestricted:
        counts = {"paths": len(unrestricted)}
        for status in (("planned", "passed") if audited else ("planned",)):
            counts[status] = sum(sum(v[status] > 0 for v in r.get("bsonTypes", {}).values()) >= 2
                                 for r in unrestricted)
        result["unrestricted"] = counts
    return result


def record(row, role, site, control=None):
    entry = row.setdefault(role, {"planned": 0})
    entry["planned"] += 1
    example = dict(site)
    if control is not None:
        example["control"] = control["step"]
    if "verified" in site:
        matched = site["verified"] and (control is None or control["verified"])
        entry["passed"] = entry.get("passed", 0) + int(matched)
        example["verified"] = matched
        if not matched:
            # A later success at this path cannot erase a different failed
            # command, failed control or position with no individual verdict.
            missed = [] if site["verified"] else [site["step"]]
            if control is not None and not control["verified"]:
                missed.append(control["step"])
            entry.setdefault("uncredited", []).append({**example, "positions": sorted(missed)})
    if "example" not in entry or example.get("verified") and not entry["example"]["verified"]:
        entry["example"] = example
