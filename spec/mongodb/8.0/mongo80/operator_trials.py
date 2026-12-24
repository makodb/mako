"""Named operator rejections with a successful control and an independent postcondition."""

from dataclasses import dataclass, replace

from .client import Call, ClientHistory
from .model import Model
from .terms import Bind, Contains, Kind, Number, OneOf, Ref, Step, require


SUITE = "operator-constraints"
PREFIX = "constraint_"
WIRE = ("wire.frame", "wire.body")
CLIENT = "client.constraint"


@dataclass(frozen=True)
class Subject:
    role: str
    operator: str
    condition: str

    @property
    def name(self):
        return PREFIX + "_".join((self.role, self.operator[1:], self.condition))


@dataclass(frozen=True, kw_only=True)
class Rejection(Step):
    subject: Subject


@dataclass(frozen=True, kw_only=True)
class RejectedCall(Call):
    subject: Subject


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


def aggregate(target, rows, control, invalid, rule, code, *, driver):
    """A successful calculation first. A single changed constraint then fails before producing a cursor."""
    require(control != invalid and rows, "two distinct pipelines on a populated collection")
    name = target.name
    m = Model(name, ("c_" if driver else "w_") + name)
    m.issue({"insert": m.collection, "documents": rows})
    m.issue({"aggregate": m.collection, "pipeline": control, "cursor": {}})
    require(m.steps[-1].expect.fields["ok"] == Number(1), "successful operator control")
    cmd = {"aggregate": m.collection, "pipeline": invalid, "cursor": {}, "$db": m.database}
    m.steps.append(Rejection((*WIRE, rule), cmd, failure(code), subject=target))
    m.issue({"find": m.collection, "filter": {}, "sort": {"_id": 1}})
    return m.finish()


def monitored(plan):
    """Keep the driver and BSON failure predicates on the same command result."""
    calls = []
    for step in plan.steps:
        cmd = dict(step.request)
        db = cmd.pop("$db")
        req = {"api": "mongoc_database_command_simple", "database": db, "command": cmd}
        absent = tuple(k for k in ("readConcern", "$readPreference", "writeConcern") if k not in cmd)
        started = {"name": step.command, "database": db, "command": Contains(cmd, absent)}
        fields = {"events": [started], "success": True, "reply": step.expect}
        args = (("client.monitor", CLIENT), step.command, req)
        if type(step) is Rejection:
            code = step.expect.fields["code"]
            reply = step.expect
            if type(code) is not int:
                # A literal code is checked on both values directly. For
                # alternatives or an unspecified positive number require
                # equality to the particular code from this same reply.
                binding = "constraintCode"
                reply = replace(reply, fields={**reply.fields, "code": Bind(binding, code)})
                code = Ref(binding)
            error = Contains({"domain": "server", "code": code, "message": Kind.NONEMPTY})
            fields.update(success=False, reply=reply, error=error)
            calls.append(RejectedCall(*args, Contains(fields), subject=step.subject))
        else:
            calls.append(Call(*args, Contains(fields, ("error",))))
    return ClientHistory("driver-" + plan.name, tuple(calls))


def programs(*, driver):
    from . import expression_constraints, group_constraints, window_constraints
    yield from window_constraints.cases(driver=driver)
    yield from group_constraints.cases(driver=driver)
    yield from expression_constraints.cases(driver=driver)


def histories():
    yield from programs(driver=False)


def clients():
    for plan in programs(driver=True):
        yield monitored(plan)
