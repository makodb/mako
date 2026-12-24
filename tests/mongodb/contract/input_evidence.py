"""Join each predicted release type rejection to its control and run positions."""

from mongo80 import idl_inputs
import declaration_coverage as declarations
import matrix
import input_report
import option_evidence
import release_inputs
import sources


def controls(audit, plan, item, failure, missed):
    """Require a one-field change on the same socket in the same history."""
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
        tests.append((step, site, {path}))
    for _, _, control, _ in option_evidence.pairs(tests):
        yield {"step": control["step"], "verified": (plan.name, control["step"]) not in missed}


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
                    if matches := list(controls(audit, plan, item, site, missed)):
                        site["controls"] = matches
                row["rejections"] = hits
            if examples := domain.get("bsonTypeExamples"):
                row["examples"] = examples
            if other := domain.get("otherDeclaration"):
                row["otherDeclaration"] = other
            rows.append(row)
    return {"totals": input_report.summarize(rows), "paths": rows}
