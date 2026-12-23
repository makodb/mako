"""Selectors versus impersonation on explicitly owned anonymous sessions."""

from dataclasses import replace

from . import sessions
from .histories import seed
from .terms import Contains, Long, SourceReview, ok, require

SUITE = "session-context"
USER = {"user": "author", "db": "books"}
ROLE = {"role": "reader", "db": "books"}
DIRECT = "killAllSessions"
PATTERN = sessions.PATTERNS


def program(case):
    require(case in ("direct", "users", "roles", "bound", "other"), "session selector")
    m = sessions.Sessions("context_" + case)
    name = m.collection
    left, right = m.start(), m.start()
    m.issue({"insert": name, "documents": seed()}, left)
    query = {"find": name, "sort": {"_id": 1}, "batchSize": 1}
    handles = [m.issue(query, owner) for owner in (left, right)]
    if case == "direct":
        m._admin("session.named", {DIRECT: [USER]}, ok())
    else:
        selectors = {"users": [USER], "roles": [ROLE]}
        if case in ("bound", "other"):
            sid = left if case == "bound" else sessions.UNUSED
            pattern = {"lsid": {"id": sid, "uid": sessions.ANONYMOUS}, **selectors}
            m._terminate([sid])
        else:
            pattern = {case: selectors[case]}
            m._terminate([left, right])
        m._admin("session.context", {PATTERN: [pattern]}, ok())
    for owner, handle in zip((left, right), handles):
        m.issue({"getMore": handle, "collection": name}, owner)
        step = m.model.steps[-1]
        public = None
        if case in ("users", "roles"):
            # Neither anonymous session is owned by this user or role.
            rows = sorted(seed(), key=lambda d: d["_id"])[1:]
            fields = {"id": Long(0), "ns": m.model.database + "." + name, "nextBatch": rows}
            expected = ok(cursor=Contains(fields))
            public = SourceReview("session.named_survival", expected)
        m.model.steps[-1] = replace(step, rules=(*step.rules, "session.context_data"), review=public)
    m.issue({"find": name, "sort": {"_id": 1}}, left)
    m.manage("endSessions", left, right)
    return m.finish()


def histories():
    for case in ("direct", "users", "roles", "bound", "other"):
        yield program(case)
