"""Conditional trace assertions. The 8.0 runner never schedules a 9.0 deployment."""

from .command_logs import CONTEXT
from .terms import require
from .trace_prose import INSERT_LOGS
from .trace_samples import child, identifier


def joined(number, driver, server):
    """Consume decoded export rows only after waiting for a matching operation."""
    require(number in (7, 8, 9), "server span example")
    traces = {row["trace"] for row in driver}
    if not traces or not all(identifier(t, 32) for t in traces):
        return False
    rows = [s for s in server if s["trace"] in traces]
    name = "insert" if number == 7 else "find"
    commands = [s for s in driver if s.get("db.command.name") == name]
    matching = [s for s in rows if s["name"] == name]
    if number == 9:
        omitted = {"hello", "ismaster", "saslstart", "saslcontinue", "authenticate"}
        return (bool(commands and matching) and not any(s["name"].lower() in omitted for s in rows))
    if not all(identifier(s["id"], 16) for s in commands):
        return False
    if number == 7:
        return len(commands) == len(matching) == 1 and child(matching[0], commands[0])
    if (len(commands) != 2 or commands[0]["id"] == commands[1]["id"]
            or commands[0]["trace"] != commands[1]["trace"]):
        return False
    return all(sum(child(row, attempt) for row in rows) == 1 for attempt in commands)


def managed(number, messages, operation=None, command=None, flags=None):
    """Test 14 uses emitted fields. Test 15 uses context sampled inside the callback."""
    require(number in (14, 15), "managed output example")
    names = ["insert-started", "insert-succeeded"]
    expected = names + (INSERT_LOGS if number == 14 else [])
    if not all(any(m["event"] == name for m in messages) for name in expected):
        return False
    if number == 14 and flags is None:
        return all(set(CONTEXT).isdisjoint(m) for m in messages)
    if (not command or not operation or not child(command, operation) or command["id"] == operation["id"]
            or not identifier(command["trace"], 32)
            or not all(identifier(s["id"], 16) for s in (operation, command))):
        return False
    for row in messages:
        if row["event"] not in expected:
            continue
        span = command if row["event"] in names else operation
        if number == 15:
            if (row.get("currentTrace"), row.get("currentSpan")) != (span["trace"], span["id"]):
                return False
        elif flags not in ("00", "01") or tuple(row.get(k) for k in CONTEXT) != (span["trace"], span["id"], flags):
            return False
    return True
