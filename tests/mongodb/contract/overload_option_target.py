"""Keep 8.0 server behavior distinct from the optional integer on a controlled failure reply."""

from contextlib import contextmanager
import socketserver
import struct
import threading
import time

from ports import available_port
from mongo80 import overload_options as model
from mongo80.terms import Long, same_pattern, Violation
import deadline_samples
import driver
import loss
import wire


class Backoff(socketserver.BaseRequestHandler):
    def handle(self):
        relay = self.server
        self.request.settimeout(10)
        try:
            with wire.connect(relay.port) as server:
                while (message := loss.frame(self.request)) is not None:
                    arrival = time.monotonic_ns()
                    command = loss.command(message)
                    if command not in (None, "hello", "isMaster", "ismaster", "insert", "endSessions"):
                        raise Violation("unexpected backoff command")
                    server.sendall(message)
                    response = loss.frame(server)
                    if response is None:
                        raise Violation("missing backoff response")
                    if command == "insert":
                        request_id, = struct.unpack_from("<i", message, 4)
                        doc = wire.reply(response, request_id)
                        if (doc.get("code") != 462 or doc.get("ok") != 0 or "baseBackoffMS" in doc
                                or set(doc.get("errorLabels", ())) != {model.BUSY, model.AGAIN}):
                            raise Violation("expected an unmodified overload reply")
                        if relay.base is not None:
                            sequence, = struct.unpack_from("<i", response, 4)
                            response = wire.answer(message, sequence, dict(doc, baseBackoffMS=relay.base))
                        relay.times.append((arrival, time.monotonic_ns()))
                    self.request.sendall(response)
        except (OSError, ValueError, Violation) as exc:
            relay.errors.append(str(exc))


@contextmanager
def controlled(port, base):
    with socketserver.ThreadingTCPServer(("127.0.0.1", available_port()), Backoff) as relay:
        relay.port, relay.base, relay.times, relay.errors = port, base, [], []
        thread = threading.Thread(target=relay.serve_forever, args=(0.01,))
        thread.start()
        try:
            yield relay
        finally:
            relay.shutdown()
            thread.join()


def invoke(plan, port, adapter):
    step, = plan.steps
    req = step.request
    uri = (f"mongodb://127.0.0.1:{port}/?appname={model.APP}&directConnection=true&retryReads=true"
           f"&retryWrites=true&maxAdaptiveRetries={req['maximum']}&serverSelectionTimeoutMS=5000")
    message, = driver.inputs(plan)
    with driver._live_calls(adapter, uri, plan, [message].__getitem__) as issue:
        start = time.monotonic_ns()
        reply = issue()
        elapsed = (time.monotonic_ns() - start) // 1000
    return reply, elapsed


def project(req, reply, stored, faults):
    attempts, starts = reply["attemptEvents"], reply["events"]
    names = [e["name"] for e in starts]
    failures, successes = [], {}
    correct = len(attempts) == 2 * len(names)
    for i, (begin, end) in enumerate(zip(attempts[::2], attempts[1::2])):
        correct &= (i < len(names) and names[i] == begin["commandName"] == end["commandName"]
                    and begin["phase"] == "started" and end["phase"] in ("failed", "succeeded")
                    and begin["requestId"] == end["requestId"])
        if end["phase"] == "failed":
            failure = end["failure"]
            failures.append(failure)
            correct &= ("enable" in req and end["commandName"] in req["enable"]["data"]["failCommands"]
                        and sorted(failure.get("errorLabels", [])) == sorted(req["enable"]["data"]["errorLabels"]))
        elif "reply" in end:
            successes[end["commandName"]] = end["reply"]
    error = reply.get("error") or reply.get("exception") or {}
    row = {"success": reply["success"], "error": error.get("code"), "stored": stored, "faults": faults,
           "started": [name for name in names if name != "killCursors"], "failed": [f.get("code") for f in failures]}
    if "option" in req:
        correct &= all(e["database"] == model.DB and e["command"].get("insert") == model.COLLECTION
                       and e["command"].get("documents") == [req["document"]] for e in starts)
        row["bases"] = [type(f["baseBackoffMS"]).__name__ + ":" + str(f["baseBackoffMS"])
                        if "baseBackoffMS" in f else "missing" for f in failures]
    else:
        first = successes.get("bulkWrite", {}).get("cursor", {})
        cursor = first.get("id")
        final = successes.get("getMore", {}).get("cursor", {})
        more = [e["command"] for e in starts if e["name"] == "getMore"]
        same = (type(cursor) is Long and cursor != 0 and first.get("ns") == "admin.$cmd.bulkWrite"
                and all(type(c.get("getMore")) is Long and c.get("getMore") == cursor and c.get("collection") == "$cmd.bulkWrite" for c in more))
        if final:
            same &= type(final.get("id")) is Long and final["id"] == 0 and final.get("ns") == first.get("ns")
            correct &= len(final.get("nextBatch", [])) == 1 and final["nextBatch"][0].get("ok") == 1
        start = starts[0]["command"] if starts else {}
        correct &= (start.get("cursor") == {"batchSize": 1} and start.get("errorsOnly") is False
                    and all(e["database"] == "admin" for e in starts)
                    and len(first.get("firstBatch", [])) == 1 and first["firstBatch"][0].get("ok") == 1
                    and successes.get("bulkWrite", {}).get("nInserted") == 2)
        same_session = bool(start.get("lsid")) and all(c.get("lsid") == start["lsid"] for c in more)
        cleanup = []
        for event in starts:
            if event["name"] == "killCursors":
                command = event["command"]
                killed = successes.get("killCursors", {}).get("cursorsKilled", [])
                ok = (command.get("killCursors") == "$cmd.bulkWrite"
                      and command.get("cursors") == [cursor] and cursor in killed)
                cleanup.append("killed" if ok else "other")
        row.update(sameSession=same_session, cleanup=cleanup)
        result = reply.get("result") or {}
        ids = result.get("insertResults", {})
        row.update(sameCursor=same, first=[int(v["idx"]) for v in first.get("firstBatch", [])],
                   next=[int(v["idx"]) for v in final.get("nextBatch", [])],
                   result={"count": int(result.get("insertedCount", 0)),
                           "ids": [ids[k]["insertedId"] for k in sorted(ids)]})
    return dict(row, correct=correct)


def observe(ports, plan, adapter):
    if (type(ports) is not tuple or len(ports) != 1 or type(ports[0]) is not int or not 0 < ports[0] < 65536
            or not any(same_pattern(plan, p) for p in model.histories())):
        raise ValueError("unregistered overload program")
    from pymongo import MongoClient
    req = plan.steps[0].request
    with MongoClient("127.0.0.1", ports[0], directConnection=True) as setup:
        enabled = setup.admin.command(req["enable"]) if "enable" in req else None
        try:
            timing = {}
            if "option" in req:
                with controlled(ports[0], req["option"]) as relay:
                    reply, duration = invoke(plan, relay.server_address[1], adapter)
                if relay.errors:
                    raise Violation(relay.errors[0])
                gaps = [(b[0] - a[1]) // 1000 for a, b in zip(relay.times, relay.times[1:])]
                timing.update(durationUS=duration, gapsUS=gaps)
            else:
                reply, _ = invoke(plan, ports[0], adapter)
        finally:
            off = {"configureFailPoint": "failCommand", "mode": "off"}
            disabled = setup.admin.command(off) if enabled else None
        faults = int(disabled["count"]) - int(enabled["count"]) if enabled else 0
        stored = [v["_id"] for v in setup[model.DB][model.COLLECTION].find().sort("_id")]
    return {**project(req, reply, stored, faults), **timing}


def validate(step, sample, compared):
    page = step.command == "bulkWrite"
    flags = {"success", "correct"} | ({"sameCursor", "sameSession"} if page else set())
    keys = {"stored", "failed", "started", "faults", "error"} | flags
    keys |= {"cleanup", "first", "next", "result"} if page else {"gapsUS", "durationUS", "bases"}
    if (type(sample) is not dict or set(sample) != keys
            or any(type(sample[k]) is not bool for k in flags) or type(sample["faults"]) is not int
            or sample["faults"] < 0 or sample["error"] is not None and type(sample["error"]) is not int
            or any(type(sample[k]) is not list or any(type(v) is not int for v in sample[k])
                   for k in ("stored", "failed"))
            or type(sample["started"]) is not list or len(sample["failed"]) > len(sample["started"])
            or any(name not in ("getMore", "bulkWrite", "insert") for name in sample["started"])):
        raise ValueError("invalid overload response")
    if page:
        result = sample["result"]
        if (type(result) is not dict or set(result) != {"ids", "count"} or type(result["count"]) is not int
                or type(result["ids"]) is not list or any(type(i) is not int for i in result["ids"])
                or type(sample["cleanup"]) is not list or any(s not in ("killed", "other") for s in sample["cleanup"])
                or any(type(sample[k]) is not list or any(type(v) is not int for v in sample[k])
                       for k in ("first", "next"))):
            raise ValueError("invalid bulk page observation")
    elif (type(sample["durationUS"]) is not int or sample["durationUS"] < 0
          or type(sample["gapsUS"]) is not list or any(type(v) is not int or v < 0 for v in sample["gapsUS"])
          or len(sample["gapsUS"]) != max(0, sample["faults"] - 1)
          or sum(sample["gapsUS"]) > sample["durationUS"] or type(sample["bases"]) is not list
          or any(type(v) is not str for v in sample["bases"]) or len(sample["bases"]) != len(sample["failed"])):
        raise ValueError("invalid retry timing")


def summarize(records, tasks, observed):
    result = deadline_samples.compare(records, tasks, observed, [], model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete backoff or page checks")
    return result
