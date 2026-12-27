"""Named operator rejections with a successful control and an independent postcondition."""

from dataclasses import dataclass, replace

from .client import Call, ClientHistory, ComparedCall
from .model import Model
from .search_service import Exchange
from .terms import Bind, Contains, IfPresent, Kind, Number, OneOf, Ref, SourceReview, Step, require, same_pattern


SUITE = "operator-constraints"
PREFIX = "constraint_"
WIRE = ("wire.frame", "wire.body")
CLIENT = "client.constraint"
DIRECT = "client.constraint_direct"
CLIENT_RULES = {"update": "client.constraint_item", "createIndexes": "client.constraint_index",
                "killCursors": "client.constraint_kill", "getParameter": "client.constraint_flags",
                "listCollections": "client.constraint_search"}


@dataclass(frozen=True)
class Subject:
    role: str
    operator: str
    condition: str

    @property
    def name(self):
        paths = {"$": "positional", "$[]": "all", "$[<identifier>]": "filtered"}
        token = paths.get(self.operator, self.operator[1:])
        return PREFIX + "_".join((self.role, token, self.condition))


@dataclass(frozen=True, kw_only=True)
class Rejection(Step):
    subject: Subject


@dataclass(frozen=True, kw_only=True)
class RejectedCall(Call):
    subject: Subject


@dataclass(frozen=True, kw_only=True)
class ComparedRejection(RejectedCall, ComparedCall):
    """A named rejection whose original predicate and separate reading are both scored."""


@dataclass(frozen=True, kw_only=True)
class SearchCall(Call):
    peer: tuple


def failure(code):
    """Pin the command code wherever the published grammar supplies one."""
    if type(code) is tuple:
        require(len(set(code)) == len(code) >= 2 and all(type(n) is int and n > 0 for n in code),
                "distinct published error codes")
        code = OneOf(code)
    else:
        require(code is None or type(code) is int and code > 0, "positive command code")
    return Contains({"ok": Number(0), "code": Kind.POSITIVE if code is None else code, "errmsg": Kind.NONEMPTY},
                    ("cursor", "writeErrors", "writeConcernError"))


def population(target, rows, *, driver, index=None):
    require(rows, "a populated collection")
    name = target.name
    collection = ("c_" if driver else "w_") + name
    m = Model(name, collection, "catalog_" + collection if index else "contract")
    m.issue({"insert": m.collection, "documents": rows})
    if index:
        m.issue(index(collection))
    return m


def reject(m, target, command, rules, code, *, invalid_type=None):
    """Require the positive result, one distinct rejection and an independent readback."""
    setup = tuple(s.command for s in m.steps[:-1])
    require(m.name == target.name and setup in (("insert",), ("insert", "createIndexes"))
            and not same_pattern(command, m.steps[-1].request),
            "distinct commands after population")
    control = m.steps[-1].expect
    require(isinstance(control, Contains) and control.fields["ok"] == Number(1), "successful operator control")
    m.steps.append(Rejection(tuple(dict.fromkeys((*WIRE, *rules))), command, failure(code),
                             subject=target, invalid_type=invalid_type))
    m.issue({"find": m.collection, "filter": {}, "sort": {"_id": 1}})
    return m.finish()


def aggregate(target, rows, control, invalid, rule, code, *, driver):
    m = population(target, rows, driver=driver)
    m.issue({"aggregate": m.collection, "pipeline": control, "cursor": {}})
    cmd = {"aggregate": m.collection, "pipeline": invalid, "cursor": {}, "$db": m.database}
    return reject(m, target, cmd, (rule,), code)


def calculated(target, rows, control, invalid, rule, *, driver):
    """Derive both sides from the spec, requiring the intended failure rule."""
    m = population(target, rows, driver=driver)
    for stages in (control, invalid):
        m.issue({"aggregate": m.collection, "pipeline": stages, "cursor": {}})
    return calculated_failure(m, target, rule)


def calculated_failure(m, target, rule):
    step = m.steps.pop()
    require(rule in step.rules, "operator rejection must exercise " + rule)
    options = step.expect.choices if isinstance(step.expect, OneOf) else (step.expect,)
    codes = []
    for option in options:
        require(option.fields["ok"] == Number(0), "operator rejection must always fail")
        code = option.fields["code"]
        if isinstance(code, Number):
            require(code.integral, "integral command error")
            codes.append(code.value)
        else:
            require(code == IfPresent(Kind.INTEGER) and len(options) == 1, "unsupported failure shape")
            codes.append(None)
    codes = codes[0] if len(codes) == 1 else tuple(codes)
    return reject(m, target, step.request, step.rules, codes)


def server_failure(reply, started, *, binding="constraintCode"):
    """Bind a nonliteral code to this reply and compare the C error in the same call."""
    code = reply.fields["code"]
    if type(code) is not int:
        reply = replace(reply, fields={**reply.fields, "code": Bind(binding, code)})
        code = Ref(binding)
    error = Contains({"domain": "server", "code": code, "message": Kind.NONEMPTY})
    return Contains({"events": [started], "success": False, "reply": reply, "error": error})


def simple_command(step, profile):
    cmd = dict(step.request)
    db = cmd.pop("$db")
    req = {"api": "mongoc_database_command_simple", "database": db, "command": cmd}
    # The raw database API does not use write mode for an insert.
    # Direct replica connections apply the Single topology OP_MSG rule.
    emitted = cmd
    if profile == "replica":
        require("$readPreference" not in cmd, "default primary preference")
        emitted = {**cmd, "$readPreference": {"mode": "primaryPreferred"}}
    absent = tuple(k for k in ("readConcern", "$readPreference", "writeConcern") if k not in emitted)
    started = {"name": step.command, "database": db, "command": Contains(emitted, absent)}
    return req, started


def monitored(plan):
    """Keep the driver and BSON failure predicates on the same command result."""
    from . import date_readings, pipeline_constraints
    calls = []
    for step in plan.steps:
        req, started = simple_command(step, plan.profile)
        extra = (DIRECT,) if plan.profile == "replica" else ()
        fields = {"events": [started], "success": True, "reply": step.expect}
        rule = CLIENT_RULES.get(step.command, CLIENT)
        if step.command == "findAndModify" or "limits.filter_command" in step.rules:
            rule = "client.filter_command"
        args = (("client.monitor", rule, *extra), step.command, req)
        if type(step) is Rejection and "writeErrors" in step.expect.fields:
            # The simple command API reports envelope success. Its reply
            # retains the failed item and the zero write counts.
            require(step.command == "update" and step.expect.fields["ok"] == Number(1), "item failure envelope")
            calls.append(RejectedCall(*args, Contains(fields, ("error",)), subject=step.subject))
        elif type(step) is Rejection:
            from . import find_constraints
            call = RejectedCall(*args, server_failure(step.expect, started), subject=step.subject)
            if type(step.subject) is find_constraints.Subject:
                call = replace(call, rules=(*call.rules, find_constraints.CLIENT))
            calls.append(call)
        elif type(step) is Exchange:
            require(step.command == "aggregate" and step.peer and not step.review, "one scripted search control")
            rules = (*args[0], "client.constraint_search")
            calls.append(SearchCall(rules, step.command, req, Contains(fields, ("error",)), peer=step.peer))
        else:
            call = Call(*args, Contains(fields, ("error",)))
            if pipeline_constraints.PRESERVED in step.rules:
                call = replace(call, rules=(*call.rules, pipeline_constraints.CLIENT))
            if step.review and step.review.rule != date_readings.STORED:
                require(step.review.rule == "limits.positive_skip" and "limits.zero_skip" in step.rules,
                        "known zero skip comparison")
                call = replace(call, rules=(*call.rules, "client.constraint_zero"))
                call = ComparedCall.alongside(call, "client.positive_skip", server_failure(step.review.expect, started))
            calls.append(call)
        if step.review and step.review.rule in date_readings.CLIENT:
            primary = calls[-1]
            reply = Contains({**fields, "reply": step.review.expect}, ("error",))
            comparison = date_readings.CLIENT[step.review.rule]
            if type(primary) is RejectedCall:
                keys = (*primary.rules, "client.disputed_date")
                calls[-1] = ComparedRejection(keys, primary.command, primary.request, primary.expect,
                                              SourceReview(comparison, reply), subject=primary.subject)
            else:
                require(step.review.rule == date_readings.STORED, "date readback")
                calls[-1] = ComparedCall.alongside(primary, comparison, reply)
    return ClientHistory("driver-" + plan.name, tuple(calls), profile=plan.profile)


def programs(*, driver):
    from . import find_constraints, pipeline_constraints
    from . import diagnostic_constraints, expression_constraints, expression_domains, group_constraints
    from . import filter_constraints, query_constraints, rank_constraints, search_constraints, stage_constraints
    from . import stream_constraints
    from . import update_constraints, window_constraints
    yield from window_constraints.cases(driver=driver)
    yield from group_constraints.cases(driver=driver)
    yield from expression_constraints.cases(driver=driver)
    yield from expression_domains.cases(driver=driver)
    yield from find_constraints.cases(driver=driver)
    yield from pipeline_constraints.cases(driver=driver)
    yield from update_constraints.cases(driver=driver)
    yield from filter_constraints.cases(driver=driver)
    yield from query_constraints.cases(driver=driver)
    yield from stage_constraints.cases(driver=driver)
    yield from diagnostic_constraints.cases(driver=driver)
    yield from stream_constraints.cases(driver=driver)
    yield from rank_constraints.cases(driver=driver)
    yield from search_constraints.cases(driver=driver)


def histories():
    yield from programs(driver=False)


def clients():
    for plan in programs(driver=True):
        yield monitored(plan)
