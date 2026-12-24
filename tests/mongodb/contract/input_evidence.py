"""Join each predicted release type rejection to its control and run positions."""

from functools import cache

from mongo80 import command_aliases, external_pipes, idl_inputs
from mongo80.terms import Step, same_pattern
import declaration_coverage as declarations
import matrix
import input_report
import option_evidence
import release_inputs
import sources


@cache
def special_plans():
    """Only these complete, registered schedules admit special input controls."""
    from mongo80 import applier_tasks, declared_placement, declared_queries, resharding_fields
    histories = (declared_placement.alias(), *declared_queries.feeds(), applier_tasks.movement(),
                 *(resharding_fields.submit(m) for m in ("preset", "interval", "zone")))
    return {h.name: h for h in histories}


def special(plan, bad_index, good_index, path):
    """Classify the two literal requests without changing either schedule."""
    reference = special_plans().get(plan.name)
    if reference is None or not same_pattern(plan, reference):
        return None
    bad, good = plan.steps[bad_index - 1], plan.steps[good_index - 1]
    if (bad.command != good.command or matrix.outcome(bad.expect) != "error"
            or matrix.outcome(good.expect) != "ok" or bad.start_before or bad_index >= good_index - good.start_before
            or any(s.reopen_before or s.pending is not None for s in (bad, good))
            or (bad.on_member, bad.flags, bad.sequence) != (good.on_member, good.flags, good.sequence)
            or not option_evidence.only_change(bad.request, good.request, path)):
        return None
    if type(bad) is type(good) is command_aliases.Alias:
        # The declared namespace argument is the literal first key.
        # The manual ledger records the canonical command name instead.
        if path == next(iter(bad.request)) == next(iter(good.request)) and bad.invalid_type == good.command:
            return "alias"
    if type(bad) is type(good) is Step and good.start_before:
        return "overlap"
    if type(bad) is Step and type(good) is external_pipes.Input and good.feeds:
        return "feed"
    return None


def controls(audit, plan, item, failure, missed):
    """Keep plain pairs separate from controlled feeds and concurrent submissions."""
    path = item["path"]
    bad = plan.steps[failure["step"] - 1]
    tests = [(bad, failure, {path})]
    for i, step in enumerate(plan.steps, 1):
        if (step.command != bad.command or i == failure["step"] or "api" in step.request
                or (plan.name, i) not in audit.scopes or matrix.outcome(step.expect) not in ("ok", "exit")):
            continue
        scope = audit.scopes[plan.name, i]
        values = list(release_inputs.occurrences(step.request, path))
        if not values or not all(max(idl_inputs.domain(field, v, audit.types, scope)
                                     for field in item["definitions"]) >= idl_inputs.Form.CUSTOM for v in values):
            continue
        start, stop = sorted((i, failure["step"]))
        if any(getattr(s, "reopen_before", False) for s in plan.steps[start:stop]):
            continue
        site = {"step": i, "history": plan.name, "profile": plan.profile, "suite": failure["suite"]}
        if step.start_before or type(step) in (command_aliases.Alias, external_pipes.Input):
            if role := special(plan, failure["step"], i, path):
                control = {"step": i, "verified": (plan.name, i) not in missed}
                if role != "alias":
                    control.update(schedule=role, submitted=i - step.start_before,
                                   complete=all(name != plan.name for name, _ in missed))
                yield control
            continue
        tests.append((step, site, {path}))
    for _, _, control, _ in option_evidence.pairs(tests):
        yield {"step": control["step"], "verified": (plan.name, control["step"]) not in missed}


@cache
def restricted_plans():
    from mongo80 import catalog_declarations, declared_encryption, declared_sessions, declared_storage, oplog_replay
    plans = (catalog_declarations.reject("temp", 14, temp="invalid"), declared_storage.replay_options("preCondition"),
             *(oplog_replay.reserved(k) for k in ("prepare", "partialTxn", "count")),
             *(h for h in declared_encryption.histories(driver=False) if h.name.endswith("eccCollection")),
             *(declared_sessions.history(cmd, field, driver=False)
               for cmd, field in declared_sessions.fields() if (cmd, declared_sessions.key(cmd, field))
               in input_report.RESTRICTIONS))
    return {p.name: p for p in plans}


def without(request, fields):
    """Remove just the selected leaves of one literal request."""
    from copy import deepcopy
    result = deepcopy(request)
    for path in fields:
        node = result
        *keys, leaf = path.split(".")
        for key in keys:
            if key.endswith("[]"):
                node, = node[key[:-2]]
            else:
                node = node[key]
        del node[leaf]
    return result


def omission(audit, plan, item, site, missed):
    """A restriction needs a typed error and success with the field removed."""
    path = item["path"]
    command = site["command"]
    kind, typed, allowed = input_report.RESTRICTIONS[command, path]
    reference = restricted_plans().get(plan.name)
    if reference is None or not same_pattern(reference, plan):
        return None
    bad = plan.steps[site["step"] - 1]
    if type(bad) is not Step or matrix.outcome(bad.expect) != "error":
        return None
    removed = input_report.removed_fields(path)
    ordinary = without(bad.request, removed)
    checks = []
    for i, step in enumerate(plan.steps, 1):
        if i <= site["step"] or step.command != command:
            continue
        if (type(step) is not Step or step.on_member != bad.on_member or step.flags != bad.flags
                or step.sequence != bad.sequence or step.reopen_before or step.start_before or step.pending):
            return None
        position = {"step": i, "verified": (plan.name, i) not in missed}
        outcome = matrix.outcome(step.expect)
        if typed in step.rules and outcome == "error":
            values = list(release_inputs.occurrences(step.request, path))
            scope = audit.scopes[plan.name, i]
            if (len(values) != 1 or not option_evidence.only_change(bad.request, step.request, path)
                    or max(idl_inputs.domain(f, values[0], audit.types, scope)
                           for f in item["definitions"]) < idl_inputs.Form.CUSTOM):
                return None
            checks.append(position)
        elif allowed in step.rules and outcome == "ok" and option_evidence.same(ordinary, step.request) and checks:
            return {"reason": kind, "typedRule": typed, "ordinaryRule": allowed, "removed": removed,
                    "typed": checks, "ordinary": position, "complete": all(name != plan.name for name, _ in missed)}
        else:
            return None
    return None


def collect(programs, missed):
    # Import here to avoid loading command discovery with the evidence reader.
    from contract import handles
    inventory = sources.rows("declarations")
    types = {row["symbol"]: row for row in inventory if "command" not in row}
    commands = {row["command"]: row for row in inventory if "command" in row}
    audit = release_inputs.RequestAudit(types, handles)
    histories = [plan for _, plan in programs.values()]
    requests = declarations.input_requests(histories, audit)
    generic = [pair for group in requests.values() for pair in group]
    for _, site in generic:
        site["suite"] = programs[site["history"]][0]
        site["verified"] = (site["history"], site["step"]) not in missed
    rows = []
    for command in ("*", *sorted(commands)):
        if command == "*":
            paths = declarations.field_paths(types["GenericArguments"], types)
            calls = generic
        else:
            paths = declarations.declarations(commands[command], types)
            calls = requests[command]
        for item in declarations.inputs(paths, calls, set(), audit):
            domain = item["domain"]
            row = {"command": command, "path": item["path"], "boundary": domain["boundary"]}
            if hits := domain.get("rejectionSites"):
                for site in hits:
                    plan = programs[site["history"]][1]
                    if (command, item["path"]) in input_report.RESTRICTIONS:
                        if proof := omission(audit, plan, item, site, missed):
                            site["omission"] = proof
                    for control in controls(audit, plan, item, site, missed):
                        key = "scheduledControls" if "schedule" in control else "controls"
                        site.setdefault(key, []).append(control)
                row["rejections"] = hits
            if examples := domain.get("bsonTypeExamples"):
                row["examples"] = examples
            if other := domain.get("otherDeclaration"):
                row["otherDeclaration"] = other
            rows.append(row)
    return {"totals": input_report.summarize(rows), "paths": rows}
