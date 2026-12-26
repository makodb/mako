"""Change one tag after stepping down the only voter of a disposable set."""

from dataclasses import replace

from . import forced_stepdown, stable_client, topology
from .operator_trials import WIRE, failure
from .option_pairs import monitored
from .terms import Advanced, Bind, ConfigReplyVersion, Contains, Ref, ok, require


SUITE = "secondary-reconfiguration"
DENIED = "reconfigure.not_primary"
ACCEPTED = "reconfigure.secondary"
INSTALLED = "reconfigure.revision"
CLIENT = "client.secondary_reconfiguration"


def secondary():
    return replace(forced_stepdown.status(False), rules=(*WIRE, "option.member_state"))


def history(*, term):
    require(type(term) is bool, "one of two term profiles")
    p = topology.Primary("force_" + ("term" if term else "omitted"))
    p.confirm()
    p.config(True)
    steps = p.model.steps
    p.config()
    unchanged = steps.pop()
    p.reconfigure(region="east")
    proposal = steps.pop().request
    if term:
        proposal = {**proposal, "replSetReconfig": {**proposal["replSetReconfig"], "term": 55}}
    steps.append(replace(forced_stepdown.status(True), rules=(*WIRE, "option.member_state")))
    down = {"replSetStepDown": forced_stepdown.SECONDS, "secondaryCatchUpPeriodSecs": 0, "force": True}
    p.admin("reconfigure.step_down", down, ok())
    steps.append(secondary())
    p.admin(DENIED, proposal, failure(10107))
    steps.extend((secondary(), unchanged))
    p.admin(ACCEPTED, {**proposal, "force": True}, ok())
    # A forced reconfiguration advances beyond the proposed version.
    # Never assume the particular increment or issue a write on the secondary.
    p.config()
    follow = steps.pop()
    fields = follow.expect.fields["config"].fields
    for expected in (Bind("forcedRevision", Advanced(Ref("version"), 2)), Ref("forcedRevision")):
        config = Contains({**fields, "version": ConfigReplyVersion(expected)}, ("term",))
        reply = replace(follow.expect, fields={**follow.expect.fields, "config": config})
        steps.append(replace(follow, rules=(*WIRE, INSTALLED), expect=reply))
    p.admin("option.member_release", {"replSetFreeze": 0}, ok())
    return p.model.finish()


def histories(*, driver):
    for term in (False, True):
        plan = history(term=term)
        yield next(stable_client.ordinary([monitored(plan, CLIENT)])) if driver else plan
