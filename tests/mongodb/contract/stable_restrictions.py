"""Explain stable declarations that cannot be credited by ordinary strict acceptance tests."""

import json

import stable_fields
import strict_fields


LIMITS = {
    ("create", "temp"): "internal output stage",
    ("create", "encryptedFields"): "required unstable array",
    ("endSessions", "endSessions[].txnUUID"): "parent session required",
    ("endSessions", "endSessions[].txnNumber"): "parent session required",
    ("commitTransaction", "commitTimestamp"): "prepared transaction required",
}
PREPARED = "prepared_commit"
RESTRICTED = "api_stable_restricted_"
SESSION = "api_stable_session_"


def ensure(condition, detail):
    if not condition:
        raise ValueError("stable restriction evidence: " + detail)


def cases(command, path, parent, exclusions):
    """Bound each rejection to a separate omission control. Use one-based positions."""
    if parent or path == "encryptedFields":
        branch = parent or "encryptedFields.fields"
        for name, spec in exclusions.items():
            if spec["command"] == command and spec["path"] == branch:
                yield name, spec["trial"], name, spec["control"], spec["code"], spec["role"]
    elif path == "commitTimestamp":
        for label, code in (("zero", 72), ("timestamp", 72), ("number", 14)):
            yield RESTRICTED + label, 6, RESTRICTED + "omitted", 6, code, label
    else:
        for prefix in ("", "driver-"):
            if path == "temp":
                offset = int(bool(prefix))
                for flag in ("enabled", "disabled"):
                    name = prefix + RESTRICTED + flag
                    yield name, 2 + offset, name, 4 + offset, "positive", flag
            else:
                for kind in (("uuid",) if path.endswith("txnUUID") else ("pair", "number")):
                    name = prefix + SESSION + kind
                    yield name, 5, name, 8, 72, kind


def evidence(rows, sites, names, missed):
    fields, _ = stable_fields.inventory(rows)
    accepted = {k for site in sites for k in site["fields"]}
    allowed = {(s["history"], s["step"]): s["command"] for s in sites}
    failed = {name for name, _ in missed}
    excluded = strict_fields.definitions(rows)
    records = []
    for i, item in enumerate(fields):
        command, path, parent = item["command"], item["path"], item["unstableParent"]
        reason = "unstable ancestor" if parent else LIMITS.get((command, path))
        ensure((i in accepted) == (reason is None), f"review disposition for {command}.{path}")
        if reason is None:
            continue
        probes = []
        for name, n, other, control, code, kind in cases(command, path, parent, excluded):
            ensure(name in names and other in names, f"missing history for {path}")
            ensure((name, n) not in allowed and allowed.get((other, control)) == command, "control for " + name)
            probes.append({"history": name, "step": n, "code": code, "role": kind,
                           "control": other, "controlStep": control, "trialPassed": (name, n) not in missed,
                           "controlPassed": (other, control) not in missed,
                           "complete": name not in failed and other not in failed})
        ensure(probes, f"missing rejection evidence for {command}.{path}")
        records.append({"field": i, "reason": reason, "probes": probes})
    ensure(PREPARED in names, "missing separate prepared control")
    return {"restrictions": records, "prepared": {"history": PREPARED, "step": 7,
            "passed": (PREPARED, 7) not in missed, "complete": PREPARED not in failed}}


def validate(programs, rows, sites, missed):
    """Check actual programs before reporting. Unstable roots have their own full validation."""
    from mongo80.terms import Bind, Kind, Long, Number, Ref, Timestamp, same_pattern
    from copy import deepcopy
    fields, _ = stable_fields.inventory(rows)
    data = evidence(rows, sites, programs, missed)
    checked = set()
    for record in data["restrictions"]:
        field = fields[record["field"]]
        command, path = field["command"], field["path"]
        for probe in record["probes"]:
            name, n = probe["history"], probe["step"]
            if (name, n) in checked:
                continue
            checked.add((name, n))
            suite, plan = programs[name]
            trial = plan.steps[n - 1]
            after = programs[probe["control"]][1].steps[probe["controlStep"] - 1]
            ensure(suite == "all" and trial.command == after.command == command, "unexpected trial " + name)
            body, reply = trial.request, trial.expect
            if name.startswith("driver-"):
                event, = reply.fields["events"]
                ensure(reply.fields["success"] is False and event["name"] == command, "wrong C verdict " + name)
                body = event["command"].fields
                wire = reply.fields["reply"].fields["code"]
                expected = Ref(wire.name) if type(wire) is Bind else wire
                ensure(reply.fields["error"].fields["code"] == expected, "C error mismatch " + name)
                reply = reply.fields["reply"]
            code = probe["code"]
            if code == "positive":
                code = Kind.POSITIVE
                if name.startswith("driver-"):
                    ensure(type(wire) is Bind and wire.kind is code, "unbound positive error")
                    code = wire
            ensure(reply.fields["ok"] == Number(0) and reply.fields["code"] == code, "wrong rejection " + name)
            ensure(body.get("apiVersion") == "1" and body.get("apiStrict") is True, "not strict " + name)
            if field["unstableParent"] or path == "encryptedFields":
                # strict_fields.validate checks these bodies against their controls,
                # including variants with a missing or populated required array.
                continue
            _, control = stable_fields.admitted(after)
            trial_body = deepcopy(body)
            role = probe["role"]
            if path == "temp":
                ensure(trial_body.pop("temp") is (role == "enabled"), "temporary flag")
            elif command == "endSessions":
                entry, = trial_body[command]
                if role in ("uuid", "pair"):
                    ensure(Kind.UUID.accepts(entry.pop("txnUUID")), "child UUID")
                if role in ("number", "pair"):
                    ensure(type(entry.pop("txnNumber")) is Long, "parent number")
            else:
                values = {"number": 5, "zero": Timestamp(0), "timestamp": Timestamp(3 << 32 | 3)}
                ensure(same_pattern(trial_body.pop("commitTimestamp"), values[role]), "timestamp value")
                ensure(not any(s.command == "prepareTransaction" for s in plan.steps), "prepared trial")
            ensure(same_pattern(trial_body, control), f"control mismatch for {name}")
    h = programs[PREPARED][1]
    setup, commit = h.steps[5:7]
    stamp = setup.expect.fields["prepareTimestamp"]
    ensure(setup.command == "prepareTransaction" and commit.command == "commitTransaction"
           and type(stamp) is Bind and stamp.kind is Kind.LOGICAL_TIME
           and commit.request["commitTimestamp"] == Ref(stamp.name, stamp.kind)
           and commit.expect.fields["ok"] == Number(1)
           and not any(k in commit.request for k in ("apiVersion", "apiStrict")), "prepared control changed")
    return data


def reconcile(recorded, rows, sites, names, missed):
    result = evidence(rows, sites, names, missed)
    ensure(json.dumps(result, sort_keys=True) == json.dumps(recorded, sort_keys=True), "result mismatch")
    return result
