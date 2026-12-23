"""Separate sockets on one private test server. Never synthesize a fault."""

import select
import time

from mongo80 import fail_points, server_faults
from mongo80.terms import Long, Violation, check, same_pattern
import wire


class EarlyReply(Violation):
    """Only a verified result on a healthy socket may have a timing-only failure."""

    def __init__(self, elapsed_ns, minimum_ms):
        self.elapsed_ns = elapsed_ns
        super().__init__(f"reply arrived after {elapsed_ns / 1_000_000:.6f} ms, expected at least {minimum_ms} ms")


class Connections:
    def __init__(self, sockets, port, plan):
        if (type(port) is not int or not 0 < port < 65536 or
                not same_pattern(plan, server_faults.bootstrap()) and
                not any(plan.name == p.name and same_pattern(plan, p) for p in fail_points.histories())):
            raise ValueError("unknown server test schedule")
        self.sockets = sockets
        self.port = port
        self.connections = {}
        self.bindings = {}
        self.pending = {}
        self.before = {i - s.start_before: (i, s) for i, s in enumerate(plan.steps, 1) if s.start_before}

    def connection(self, lane):
        if lane not in self.connections:
            self.connections[lane] = self.sockets.enter_context(wire.connect(self.port))
        return self.connections[lane]

    def send(self, index, step):
        conn = self.connection(step.lane)
        start = time.monotonic_ns()
        wire.dispatch(conn, index, step, self.bindings)
        self.pending[index] = (conn, start)

    def check(self, index, step):
        if step.pending:
            if (step.command != "find" or "failpoint.commit" not in step.rules or step.dropped
                    or index in self.before or step.start_before or step.elapsed or step.lane != fail_points.OTHER):
                raise ValueError("only the independent pre-retry read may wait for commit visibility")
            wire.exchange(self.connection(step.lane), index, step, self.bindings)
            return
        if index in self.before:
            self.send(*self.before[index])
        if not step.start_before:
            self.send(index, step)
        conn, start = self.pending.pop(index)
        if step.dropped:
            try:
                closed = conn.recv(1) == b""
            except ConnectionResetError:
                closed = True
            finished = time.monotonic_ns()
            check(step.expect, {"disconnected": closed}, self.bindings)
            self.connections.pop(step.lane).close()
        else:
            reply = wire.completion(conn, index, step)
            finished = time.monotonic_ns()
            check(step.expect, reply, self.bindings)
        if step.elapsed:
            elapsed_ns = finished - start
            if elapsed_ns < 0:
                raise Violation("monotonic clock ran backwards")
            try:
                check(step.elapsed, Long(elapsed_ns // 1_000_000), {}, "elapsed")
            except Violation as exc:
                if step.dropped:
                    raise
                raise EarlyReply(elapsed_ns, step.elapsed.minimum) from exc
        # The worker must still be waiting after observing entry and
        # throughout the competing create. Disabling may release it.
        if index in self.before or step.command == "create":
            for worker, _ in self.pending.values():
                if select.select([worker], [], [], 0)[0]:
                    raise Violation("worker replied or closed before the control operation completed")
