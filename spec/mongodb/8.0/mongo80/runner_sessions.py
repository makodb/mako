"""Check session reuse at the boundary between explicit and implicit calls."""

from dataclasses import dataclass, replace

from . import stable_client
from .client import Client, ClientHistory
from .session_client import SessionClient
from .terms import Bind, Contains, Kind, Long, Ref, require


EXPLICIT = "client.runner_session"
IMPLICIT = "client.runner_implicit"
DIRTY = "client.runner_dirty"
STATE = "client.runner_session_state"
RULES = (EXPLICIT, IMPLICIT, DIRTY)


@dataclass(frozen=True)
class Program(ClientHistory):
    """Seed and inspect with separate clients to keep the application pool fresh."""


def annotate(call, rule, identity, *, explicit=False, number=None, drop=False):
    start, = call.expect.fields["events"]
    command = start["command"]
    fields = {**command.fields, "lsid": {"id": identity}}
    absent = (*command.absent, "autocommit", "startTransaction")
    if number is None:
        absent += ("txnNumber",)
    else:
        fields.update(ordered=True, txnNumber=Long(number))
    event = {**start, "command": Contains(fields, absent)}
    request = dict(call.request)
    if explicit:
        request["useSession"] = True
    result = {**call.expect.fields, "events": [event]}
    if drop:
        require(explicit and number == 1, "only the first explicit insert can be interrupted")
        request["interruptSession"] = True
        result.update(interruptedCommand="insert", events=[event, event])
    return replace(call, rules=(*call.rules, rule), request=request, expect=Contains(result, call.expect.absent))


def program(index):
    require(index in range(3), "session runner input")
    rule = RULES[index]
    c = Client("runner_session_" + str(index))
    c.insert([{"_id": 1}])
    session = SessionClient(c.name)
    session.calls = c.calls
    session.start()
    explicit = rule != IMPLICIT
    if explicit:
        session.method("session_get_dirty", STATE, value=False)
    owner = session.active if explicit else Bind("implicitLease", Kind.UUID4, fresh=True)
    for i in range(1, 3 if rule == DIRTY else 2):
        c.insert([{"_id": i + 1}])
        c.calls[-1] = annotate(c.calls[-1], rule, owner, explicit=explicit, number=i,
                               drop=rule == DIRTY and i == 1)
        if explicit:
            session.method("session_get_dirty", STATE, value=rule == DIRTY)
    if explicit:
        session.end()
    c.find({"_id": -1})
    next_id = Bind("newLease", Kind.UUID4, fresh=True) if rule == DIRTY else Ref(owner.name)
    c.calls[-1] = annotate(c.calls[-1], rule, next_id)
    if not explicit:
        session.end()
    c.find({}, sort={"_id": 1})
    return Program("driver-" + c.name, tuple(c.calls), profile="replica", retry_writes=True, retry_reads=True)


def histories():
    return list(stable_client.ordinary(program(i) for i in range(3)))
