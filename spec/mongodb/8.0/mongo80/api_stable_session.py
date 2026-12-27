"""Stable parent session management and the two supported child forms."""

from . import api_strict_fields as api, child_sessions as child, operator_trials, option_pairs, placement
from .terms import History, ok


SUITE = "stable-session-options"
PREFIX = "api_stable_session_"
SELECT = "api.stable_session"
CLIENT = "client.stable_session"
CASES = {"id": {}, "owner": {}, "uuid": child.CHILD, "pair": child.BOTH, "number": child.NUMBER}
ROW = {"_id": 1}


def history(label, *, driver):
    ext = CASES[label]
    name = PREFIX + label
    db = ("c_" if driver else "w_") + name
    parent = {"id": child.SID} if label == "id" else child.PARENT
    selector = {**parent, **ext}
    # startSession is outside API v1. On the wire attach the owner
    # directly. The C driver manages its own implicit application session.
    steps = [child.start()]
    attach = {} if driver else {"lsid": parent}
    seed = {"insert": child.COLL, "documents": [ROW], **attach}
    steps.append(api.command(SELECT, db, seed, ok(n=1)))

    def manage(command, value, accepted):
        reply = ok() if accepted else operator_trials.failure(72)
        steps.append(api.command(SELECT, "admin", {command: [value]}, reply))

    def inspect(fields):
        query = {"find": child.COLL, **fields}
        steps.append(api.command(SELECT, db, query, placement.cursor([ROW], db + "." + child.COLL)))

    manage("refreshSessions", selector, label != "number")
    inspect(attach)
    if ext:
        manage("endSessions", selector, False)
        inspect(attach)
        manage("refreshSessions", parent, True)
    manage("endSessions", parent, True)
    inspect({})
    plan = History(name, tuple(steps), profile="replica")
    return option_pairs.monitored(plan, CLIENT) if driver else plan


def histories(*, driver):
    for label in CASES:
        yield history(label, driver=driver)


def independent(plan, index):
    # No later binding is needed once the owner is available.
    return 3 <= index < len(plan.steps)
