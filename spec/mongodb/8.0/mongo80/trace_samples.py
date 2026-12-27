"""Reduce an exported span tree and synchronous log observations to public facts."""

from .terms import require


def identifier(value, width):
    return (type(value) is str and len(value) == width and value != "0" * width
            and all(c in "0123456789abcdef" for c in value))


def unique(rows):
    return rows[0] if len(rows) == 1 else {}


def child(row, parent):
    return bool(parent and row and parent["trace"] == row["trace"] and row["parent"] == parent["id"])


def exception(row, status=None):
    name = row.get("exception.type", row.get("eventType"))
    return (type(name) is str and bool(name) and name != status and name == row.get("error.type")
            and name == row.get("eventType", name))


def measure(name, sample):
    spans = sample["spans"]
    require(all(identifier(row["trace"], 32) and identifier(row["id"], 16) for row in spans)
            and len({(row["trace"], row["id"]) for row in spans}) == len(spans), "distinct span identities")
    commands = [key for key in sample["commands"] if key != "endSessions"]
    code, result = sample.get("code"), sample["result"]
    outcome = ("ok" if result == "ok" else "failed" if name == "checkout" else
               "selection" if result == "com.mongodb.MongoTimeoutException" else
               "network" if result.startswith("com.mongodb.MongoSocket") else
               "server" if code == 2 else "other")
    facts = {"result": outcome, "commands": commands}
    primary = "insert" if name in ("insert", "transaction", "selection", "monitor") else "find"
    operation = unique([s for s in spans if s.get("db.operation.name") == primary])
    attempts = [s for s in spans if s.get("db.command.name") == primary]
    command = unique(attempts)
    transaction = unique([s for s in spans if s["name"] == "transaction"])
    traced = child(command, operation)
    if name in ("off", "on", "registered", "payload", "omitted", "explicit"):
        facts["traced"] = traced if name != "off" else bool(spans)
        facts["payload"] = command.get("payload", False)
        return facts
    if name in ("siblings", "cursor", "command_cursor"):
        more = unique([s for s in spans if s.get("db.operation.name") == "getMore"])
        get = unique([s for s in spans if s.get("db.command.name") == "getMore"])
        sent = sample.get("request")
        exchange = (type(sent) is str and sent.removeprefix("-").isdigit() and int(sent) != 0
                    and sent == sample.get("before") and sample.get("reply") == "0")
        facts.update(count=sample.get("count"), cursorExchange=exchange,
                     commandCursor=exchange and get.get("db.mongodb.cursor_id") == sent,
                     operationCursor=exchange and more.get("db.mongodb.cursor_id") == sent,
                     siblings=child(operation, transaction) and child(more, transaction) and more != operation)
        return facts
    if name in ("network", "server"):
        status = command.get("db.response.status_code")
        facts.update(status=status, commandError=exception(command),
                     operationError=child(command, operation) and exception(operation, status))
        return facts
    rows = sample["messages"]
    if name == "monitor":
        later = [m for m in rows if m["after"] and m["log"] == "org.mongodb.driver.cluster"]
        facts.update(traced=traced,
                     heartbeat=any(m["event"] == "Heartbeat succeeded" for m in later),
                     isolated=bool(operation) and all(m["trace"] != operation["trace"]
                         and m["id"] not in {s["id"] for s in spans} for m in later))
        return facts
    labels = {(s["trace"], s["id"]): "attempt" + str(i) for i, s in enumerate(attempts, 1)}
    if operation:
        labels[operation["trace"], operation["id"]] = "operation"

    def logs(events):
        return [["waiting" if m["event"].startswith("Waiting for ") else m["event"],
                 labels.get((m["trace"], m["id"]), "unrelated")]
                for m in rows if not m["after"] and m["event"] in events]

    if name == "retry":
        facts.update(attempts=len(attempts) == 2 and all(child(a, operation) for a in attempts),
                     logs=logs(("find-started", "find-failed", "find-succeeded")))
    elif name == "selection":
        facts.update(logs=logs(("Waiting for server", "Waiting for suitable server", "Server selection failed")))
    elif name == "checkout":
        facts.update(logs=logs(("Checkout started", "Checkout failed")))
    else:
        from .trace_prose import INSERT_LOGS
        selected = logs(INSERT_LOGS)
        # Stop at the end of the insert. The commit is a separate operation.
        stop = next((i for i, row in enumerate(selected, 1) if row[0] == "Connection checked in"), len(selected))
        facts.update(logs=selected[:stop] if name == "transaction" else selected)
        if name == "transaction":
            facts.update(nested=child(operation, transaction) and child(command, operation),
                         commandLogs=logs(("insert-started", "insert-succeeded")))
    return facts
