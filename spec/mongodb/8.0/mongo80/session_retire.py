"""Bounded logical-session pools at the endSessions batch boundary."""

from .client import Call, ClientHistory
from .terms import Contains, Elements, Kind, ok, require, same_pattern


PREFIX = "driver-session_retire_"
USED = "client.session_reserve"
CLOSE = "client.session_retire"
COUNTS = (2, 10000, 10001)


def session_event(name, content):
    absent = ("sessionId", "txnNumber", "startTransaction", "autocommit")
    if name == "endSessions":
        absent += ("lsid",)
    return {"name": name, "database": "admin", "command": Contains(content, absent)}


def history(count):
    require(type(count) is int and count in COUNTS, "bounded used session pool")
    identity = {"id": Kind.UUID4}
    ping = session_event("ping", {"ping": 1, "lsid": identity})
    use = Call((USED,), "ping", {"api": "mongoc_client_start_session", "retireSessions": count},
               Contains({"success": True, "ids": Elements(identity, count), "events": [ping],
                         "otherPings": Elements(ping, count - 1), "handleCount": count,
                         "pingCount": count, "distinctHandles": count, "usedInOrder": True}, ("error",)))
    counts = [min(count, 10000)] + ([count - 10000] if count > 10000 else [])
    commands = [session_event("endSessions", {"endSessions": Elements(identity, n)}) for n in counts]
    replies = [{"name": "endSessions", "reply": ok()} for _ in counts]
    close = Call((CLOSE,), "endSessions", {"api": "mongoc_client_destroy", "observeServerReplies": True},
                 Contains({"success": True, "events": commands, "serverReplies": replies,
                           "batchCounts": counts, "returnedExactlyOnce": True}, ("error", "reply")))
    return ClientHistory(PREFIX + str(count), (use, close), profile="replica")


def histories():
    return [history(n) for n in COUNTS]


def applies(plan):
    return plan.name.startswith(PREFIX) or any(
        "retireSessions" in s.request or USED in s.rules or CLOSE in s.rules for s in plan.steps)


def registered(plan):
    return type(plan) is ClientHistory and any(same_pattern(plan, p) for p in histories())
