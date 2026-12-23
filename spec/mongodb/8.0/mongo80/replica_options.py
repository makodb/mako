"""API admission on the live primary, two secondaries and an active index build."""

from dataclasses import replace

from . import admission, encrypted_catalog as catalog, live_quorum, operational_options, replica, voters
from .terms import Bind, History, Kind, Ref, require

SUITE = "replica-options"


def member(step, denied):
    require(type(step) is voters.MemberStep and not step.member_event, "fixed live participant")
    return voters.MemberStep(denied.rules, denied.request, denied.expect, via=step.via)


def exercise():
    # Each control comes from a separate schedule which tests its own
    # ordinary result. No version rejection may update an exclusion timer.
    def control(plan, rule):
        return next(s for s in plan.steps if rule in s.rules)

    handoff = voters.handoff()
    steps = [voters.hello("primary")]
    controls = (control(handoff, "voter.freeze"), control(handoff, "voter.step_down"),
                control(voters.maintenance(), "voter.maintenance_queue"),
                control(voters.sync_primary(), "voter.sync_primary"),
                control(voters.abort_idle(), "voter.idle"))
    for step in controls:
        for attempt in operational_options.attempts(step):
            steps.extend((member(step, attempt), voters.hello(step.via), voters.status(step.via)))
    rows = [{"_id": 1, "v": "retained"}]
    steps.append(voters.write(rows, collection="alive"))
    for via in voters.ROLES:
        steps.append(voters.read(via, rows, None if via == "primary" else [], collection="alive"))
    return History("voter_admission", tuple(steps), replica.VOTERS)


def quorum():
    base = live_quorum.live()
    steps = list(base.steps)
    release, = [s for s in steps if "quorum.change" in s.rules]
    waiting, = [s for s in steps if "quorum.unready" in s.rules]
    pos = steps.index(release)
    original = steps[pos + 1]
    require(original.start_before > 0 and original.command == "createIndexes", "overlapping index build")
    steps[pos + 1] = replace(original, start_before=original.start_before + 2)
    steps[pos:pos] = [member(release, admission.strict(release.request)), waiting]
    return replace(base, name="voter_quorum_api", steps=tuple(steps))


def compact():
    base = catalog.compact("options")
    step, = [s for s in base.steps if s.command == catalog.COMPACT]
    pos = base.steps.index(step)
    c = catalog.Catalog("compact_options", list(base.steps[:pos]))
    c.queue(catalog.ECOC, Bind("beforeAdmission", Kind.UUID, fresh=True))
    for attempt in operational_options.attempts(step):
        c.steps.append(attempt)
        c.queue(catalog.ECOC, Ref("beforeAdmission", Kind.UUID))
        c.empty()
    c.steps.extend(base.steps[pos:])
    return c.finish()
