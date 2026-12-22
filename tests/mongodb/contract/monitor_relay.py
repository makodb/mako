"""Bounded hello faults for one frozen application on a private standalone."""

from contextlib import contextmanager
import select
import socketserver
import struct
import threading
import time

import bsoncodec
import client_frames
import loss
from mongo80 import monitor_recovery
from mongo80.terms import Long, Violation
import wire


def error_reply(request, code):
    size, request_id, _, opcode = struct.unpack_from("<iiii", request)
    if size != len(request) or opcode not in (2004, wire.OP_MSG):
        raise Violation("invalid greeting before monitor fault")
    if opcode == 2004:
        response, header = 1, struct.pack("<iqii", 0, 0, 0, 1)
    else:
        response, header = wire.OP_MSG, struct.pack("<IB", 0, 0)
    payload = header + bsoncodec.encode({"ok": 0.0, "code": code, "errmsg": "controlled monitor error"})
    return struct.pack("<iiii", 16 + len(payload), 1, request_id, response) + payload


def delay(milliseconds):
    start = time.monotonic_ns()
    end = start + milliseconds * 1000000
    while (remaining := end - time.monotonic_ns()) > 0:
        threading.Event().wait(remaining / 1000000000)
    return Long((time.monotonic_ns() - start) // 1000000)


def identify(first, app):
    observed = client_frames.greeting(first, metadata=True)
    if observed["client"].get("application") != {"name": app}:
        raise Violation("unregistered monitor application")


class Monitor(socketserver.BaseRequestHandler):
    def handle(self):
        server = self.server
        self.request.settimeout(10)
        try:
            first = loss.frame(self.request)
            if not first:
                raise Violation("missing monitor greeting")
            identify(first, server.plan.application)
            with server.lock:
                server.accepted += 1
                ordinal = server.accepted
            if ordinal <= server.plan.times:
                action = dict(server.plan.action)
                if action.get("closeConnection"):
                    observed = {"closed": True}
                elif "errorCode" in action:
                    self.request.sendall(error_reply(first, action["errorCode"]))
                    observed = {"code": action["errorCode"]}
                else:
                    observed = {"elapsedMS": delay(action["blockTimeMS"])}
                with server.lock:
                    server.applied[ordinal] = observed
                return
            with wire.connect(server.port) as upstream:
                upstream.sendall(first)
                self.forward(upstream, ordinal)
        except (OSError, ValueError, Violation, struct.error) as exc:
            with server.lock:
                server.errors.append(str(exc))

    def forward(self, upstream, ordinal):
        # Streaming monitors can receive more than one reply for a request.
        # Forward server bytes without inspecting the target's documents.
        while True:
            ready, _, _ = select.select([self.request, upstream], [], [], 10)
            if not ready:
                raise Violation("idle monitor relay")
            try:
                if self.request in ready:
                    request = loss.frame(self.request)
                    if request is None:
                        return
                    if loss.command(request) == "insert":
                        with self.server.lock:
                            self.server.writes.append(ordinal)
                    upstream.sendall(request)
                if upstream in ready:
                    data = upstream.recv(65536)
                    if not data:
                        return
                    self.request.sendall(data)
            except (ConnectionResetError, BrokenPipeError):
                # Pool destruction cancels outstanding monitoring reads.
                return


@contextmanager
def observe(port, plan):
    if (type(port) is not int or not 0 < port < 65536 or type(plan) is not monitor_recovery.Recovery
            or plan not in monitor_recovery.histories()):
        raise ValueError("invalid private monitor program")
    with socketserver.ThreadingTCPServer(("127.0.0.1", 0), Monitor) as relay:
        relay.plan = plan
        relay.port = port
        relay.errors, relay.applied, relay.writes = [], {}, []
        relay.accepted = 0
        relay.lock = threading.Lock()
        thread = threading.Thread(target=relay.serve_forever, args=(0.01,))
        thread.start()
        try:
            yield relay
        finally:
            relay.shutdown()
            thread.join()
    if relay.errors:
        raise Violation(relay.errors[0])
