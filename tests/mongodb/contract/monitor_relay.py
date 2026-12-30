"""Bounded hello and application faults on a private standalone."""

from contextlib import contextmanager
import select
import socketserver
import struct
import threading
import time

from ports import available_port
import bsoncodec
import client_frames
import loss
from mongo80 import monitor_recovery
from mongo80.terms import Long, Violation
import wire


def error_reply(request, code, *, response_to=None):
    size, request_id, _, opcode = struct.unpack_from("<iiii", request)
    if size != len(request) or opcode not in (2004, wire.OP_MSG):
        raise Violation("invalid greeting before monitor fault")
    if opcode == 2004:
        response, header = 1, struct.pack("<iqii", 0, 0, 0, 1)
    else:
        response, header = wire.OP_MSG, struct.pack("<IB", 0, 0)
    payload = header + bsoncodec.encode({"ok": 0.0, "code": code, "errmsg": "controlled monitor error"})
    correlation = request_id if response_to is None else response_to
    return struct.pack("<iiii", 16 + len(payload), 1, correlation, response) + payload


def delay(milliseconds):
    start = time.monotonic_ns()
    end = start + milliseconds * 1000000
    while (remaining := end - time.monotonic_ns()) > 0:
        threading.Event().wait(remaining / 1000000000)
    return Long((time.monotonic_ns() - start) // 1000000)


def identify(first, app, *, allow_control=False):
    observed = client_frames.greeting(first, metadata=True)
    if allow_control and "application" not in observed["client"]:
        return False
    if observed["client"].get("application") != {"name": app}:
        raise Violation("unregistered monitor application")
    return True


def reserve(server, *, streaming, command="", ordinal=None):
    with server.lock:
        if server.plan.checkout and ordinal != 3:
            if ordinal is not None and ordinal > 3:
                raise Violation("unexpected retry during a disabled-retry checkout")
            return None
        if server.plan.checkout and not server.rtt.is_set():
            raise Violation("checkout before discovery and RTT poll")
        if command != server.plan.intercept or server.issued >= server.plan.times:
            return None
        if server.plan.after_insert:
            # An established monitor must first fail on a streamed reply.
            # Paired operations instead wait for the acknowledged seed.
            if not server.acknowledged or (not command and not streaming and not server.issued):
                return None
        server.issued += 1
        return server.issued


class Cancellation:
    """Record the first awaitable hello until the client's side closes."""

    def __init__(self):
        self.ready = threading.Event()
        self.lock = threading.Lock()
        self.socket = None
        self.fault = False
        self.closed = False
        self.before_retry = False

    def pending(self, ordinal):
        with self.lock:
            if self.socket is None:
                self.socket = ordinal
                self.ready.set()

    def arm(self):
        if not self.ready.wait(3):
            raise Violation("no active monitor at the application fault")
        with self.lock:
            if self.closed:
                raise Violation("monitor closed before the application fault")
            self.fault = True

    def disconnected(self, ordinal):
        with self.lock:
            if self.socket == ordinal:
                self.closed = True

    def retry(self):
        with self.lock:
            self.before_retry = self.fault and self.closed


class Monitor(socketserver.BaseRequestHandler):
    def interrupt(self, request, ordinal, *, response_to=None):
        action = dict(self.server.plan.action)
        observed = {}
        if self.server.cancel is not None:
            self.server.cancel.arm()
        if self.server.barrier is not None:
            try:
                self.server.barrier.wait()
            except threading.BrokenBarrierError as exc:
                raise Violation("application requests did not overlap") from exc
        if action.get("blockConnection"):
            observed["elapsedMS"] = delay(action["blockTimeMS"])
        if action.get("closeConnection"):
            observed["closed"] = True
        if "errorCode" in action:
            error = error_reply(request, action["errorCode"], response_to=response_to)
            # An interrupted connection can time out during the scheduled delay.
            try:
                self.request.sendall(error)
            except (ConnectionResetError, BrokenPipeError):
                pass
            else:
                observed["code"] = action["errorCode"]
        with self.server.lock:
            self.server.applied[ordinal] = observed
        return action.get("closeConnection") or "errorCode" in action

    def handle(self):
        server = self.server
        self.request.settimeout(10)
        try:
            first = loss.frame(self.request)
            if not first:
                raise Violation("missing monitor greeting")
            application = identify(first, server.plan.application, allow_control=server.passive)
            ordinal = 0
            if application:
                with server.lock:
                    server.accepted += 1
                    ordinal = server.accepted
                if server.passive and ordinal >= 3 and not server.rtt.is_set():
                    raise Violation("application connection before initial RTT response")
            fault = None if server.passive else reserve(server, streaming=False, ordinal=ordinal)
            if fault is not None and self.interrupt(first, fault):
                return
            with wire.connect(server.port) as upstream:
                upstream.sendall(first)
                self.forward(upstream, ordinal)
        except (OSError, ValueError, Violation, struct.error) as exc:
            with server.lock:
                server.errors.append(str(exc))

    def forward(self, upstream, ordinal):
        # Match only command names, header flags and correlation IDs.
        # A streaming monitor can receive several replies to one hello.
        streaming, write, poll = False, False, False
        while True:
            ready, _, _ = select.select([self.request, upstream], [], [], 10)
            if not ready:
                raise Violation("idle monitor relay")
            try:
                if self.request in ready:
                    try:
                        request = loss.frame(self.request)
                    except ConnectionResetError:
                        request = None
                    if request is None:
                        if self.server.cancel is not None:
                            self.server.cancel.disconnected(ordinal)
                        return
                    command = loss.command(request)
                    streaming = command == "hello" and bool(struct.unpack_from("<I", request, 16)[0] & 65536)
                    if self.server.plan.checkout and ordinal == 2:
                        if command not in ("hello", "isMaster", "ismaster", None) or streaming:
                            raise Violation("expected a polling hello on the RTT connection")
                        poll = True
                    write = ordinal > 0 and command == "insert"
                    if self.server.plan.intercept and command in ("insert", "find"):
                        with self.server.lock:
                            self.server.operations.append({"command": command, "socket": ordinal})
                            if self.server.cancel is not None and len(self.server.operations) == 3:
                                self.server.cancel.retry()
                        fault = reserve(self.server, streaming=False, command=command)
                        if fault is not None and self.interrupt(request, fault):
                            return
                    if write:
                        with self.server.lock:
                            self.server.writes.append(ordinal)
                    upstream.sendall(request)
                    if streaming and self.server.cancel is not None:
                        self.server.cancel.pending(ordinal)
                if upstream in ready:
                    data = loss.frame(upstream)
                    if not data:
                        return
                    if write:
                        with self.server.lock:
                            self.server.acknowledged = True
                        write = False
                    if streaming and self.server.plan.after_insert:
                        fault = reserve(self.server, streaming=True)
                        correlation, = struct.unpack_from("<i", data, 8)
                        if fault is not None and self.interrupt(request, fault, response_to=correlation):
                            return
                    self.request.sendall(data)
                    if poll:
                        self.server.rtt.set()
                        poll = False
            except (ConnectionResetError, BrokenPipeError):
                # Pool destruction cancels outstanding monitoring reads.
                return


@contextmanager
def observe(port, plan, *, passive=False):
    if (type(port) is not int or not 0 < port < 65536 or type(plan) is not monitor_recovery.Recovery
            or plan not in monitor_recovery.histories()):
        raise ValueError("invalid private monitor program")
    if passive and (not plan.checkout or plan.after_insert or plan.intercept):
        raise ValueError("passive gate requires a polling checkout")
    with socketserver.ThreadingTCPServer(("127.0.0.1", available_port()), Monitor) as relay:
        relay.plan = plan
        relay.passive = passive
        relay.port = port
        relay.errors, relay.applied, relay.writes = [], {}, []
        relay.operations = []
        relay.rtt = threading.Event()
        relay.overlap = threading.Event()
        relay.cancel = Cancellation() if plan.cancel_check else None
        relay.barrier = (threading.Barrier(2, action=relay.overlap.set, timeout=5)
                         if plan.intercept and plan.after_insert and not plan.retry_writes else None)
        relay.accepted = 0
        relay.issued = 0
        relay.acknowledged = False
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
