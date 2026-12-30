"""Check the driver's handling of a closed set of reply types. Upstream requests are unchanged."""

from dataclasses import replace
import socketserver
import struct
import threading

from ports import available_port
from mongo80 import reply_sections as model
from mongo80.terms import same_pattern, Violation
import deadline_samples
import driver
import loss
import wire


def first_response(case, request, response):
    # Only a successful, uncompressed ping from this process's private server qualifies.
    request_id, = struct.unpack_from("<i", request, 4)
    if (case not in model.CASES or loss.command(request) != "ping" or wire.reply(response, request_id).get("ok") != 1
            or struct.unpack_from("<iI", response, 12) != (wire.OP_MSG, 0) or response[20] != 0):
        raise Violation("expected a successful local ping with a single reply body")
    if case == "ordinary":
        return response
    if case == "unknown":
        return response[:20] + b"\x7f" + response[21:]
    result = response + b"\x7f" + wire.encode({})
    return struct.pack("<i", len(result)) + result[4:]


class Listener(socketserver.BaseRequestHandler):
    def handle(self):
        state = self.server
        self.request.settimeout(12)
        try:
            with wire.connect(state.port) as upstream:
                while (request := loss.frame(self.request)) is not None:
                    command = loss.command(request)
                    if command not in (None, "hello", "isMaster", "ismaster", "ping", "endSessions"):
                        raise Violation("unexpected ping test command")
                    upstream.sendall(request)
                    response = loss.frame(upstream)
                    if response is None:
                        raise Violation("no upstream reply")
                    if command == "ping":
                        state.pings.append(self.request)
                        if len(state.pings) == 1:
                            response = first_response(state.case, request, response)
                    self.request.sendall(response)
        except (BrokenPipeError, ConnectionResetError):
            pass
        except (ValueError, OSError, Violation) as error:
            state.errors.append(str(error))
        finally:
            if state.pings and state.pings[0] is self.request:
                state.closed.set()


def observe(ports, plan, adapter):
    if (type(ports) is not tuple or len(ports) != 1 or type(ports[0]) is not int or not 0 < ports[0] < 65536
            or not any(same_pattern(plan, p) for p in model.histories())):
        raise ValueError("unregistered ping exchange")
    step, = plan.steps
    batch = replace(plan, steps=(step, step))
    messages = list(driver.inputs(batch))
    with socketserver.ThreadingTCPServer(("127.0.0.1", available_port()), Listener) as state:
        state.port, state.case, state.closed = ports[0], step.request["section"], threading.Event()
        state.pings, state.errors = [], []
        thread = threading.Thread(target=state.serve_forever, args=(0.02,))
        thread.start()
        try:
            uri = (f"mongodb://127.0.0.1:{state.server_address[1]}/?directConnection=true&retryReads=false"
                   "&retryWrites=false&serverSelectionTryOnce=false&serverSelectionTimeoutMS=7500")
            with driver._live_calls(adapter, uri, batch, messages.__getitem__) as advance:
                first = advance()
                # Observe closure before the next application call or adapter shutdown could close the socket.
                closed = state.closed.wait(0.15 if state.case == "ordinary" else 2)
                second = advance()
        finally:
            state.shutdown()
            thread.join()
    if state.errors:
        raise Violation(state.errors[0])
    peers = {}
    samples = (first, second)
    return {"success": [r["success"] is True and r["reply"].get("ok") == 1 for r in samples],
            "invalidReply": [r.get("error", {}).get("invalidReply", False) for r in samples],
            "events": [[e["phase"] for e in r["attemptEvents"] if e["commandName"] == "ping"] for r in samples],
            "sockets": [peers.setdefault(sock, len(peers)) for sock in state.pings],
            "replies": len(state.pings), "closedBeforeReuse": closed}


def validate(step, sample, compared):
    if (type(sample) is not dict or set(sample) != {"success", "invalidReply", "events", "sockets",
                                                  "replies", "closedBeforeReuse"}
            or type(sample["closedBeforeReuse"]) is not bool or type(sample["replies"]) is not int
            or type(sample["sockets"]) is not list or len(sample["sockets"]) != sample["replies"]
            or any(type(i) is not int or not 0 <= i <= n for n, i in enumerate(sample["sockets"]))
            or any(type(sample[k]) is not list or len(sample[k]) != 2 for k in ("success", "invalidReply", "events"))
            or any(type(b) is not bool for b in sample["success"] + sample["invalidReply"])
            or any(a and b for a, b in zip(sample["success"], sample["invalidReply"]))
            or any(type(row) is not list or any(v not in ("started", "succeeded", "failed") for v in row)
                   for row in sample["events"])):
        raise ValueError("invalid ping section observation")


def summarize(records, tasks, observed):
    result = deadline_samples.compare(records, tasks, observed, [], model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete reply section run")
    return result
