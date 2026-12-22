"""Separate sockets on one private test server. Never synthesize a fault."""

import select
import time

from mongo80 import fail_points, server_faults
from mongo80.terms import Long, Violation, check
import wire


class Connections:
    def __init__(self, sockets, port, plan):
        if (type(port) is not int or not 0 < port < 65536 or
                plan != server_faults.bootstrap() and plan not in fail_points.histories()):
            raise ValueError("unknown server test schedule")
        self.sockets = sockets
        self.port = port
        self.connections = {}
        self.bindings = {}
        self.pending = {}
        self.before = {i - 1: s for i, s in enumerate(plan.steps, 1) if s.start_before == 1}

    def send(self, index, step):
        if step.lane not in self.connections:
            self.connections[step.lane] = self.sockets.enter_context(wire.connect(self.port))
        conn = self.connections[step.lane]
        start = time.monotonic_ns()
        wire.dispatch(conn, index, step, self.bindings)
        self.pending[index] = (conn, start)

    def check(self, index, step):
        if index in self.before:
            self.send(index + 1, self.before[index])
        if not step.start_before:
            self.send(index, step)
        conn, start = self.pending.pop(index)
        if step.dropped:
            try:
                closed = conn.recv(1) == b""
            except ConnectionResetError:
                closed = True
            check(step.expect, {"disconnected": closed}, self.bindings)
            self.connections.pop(step.lane).close()
        else:
            check(step.expect, wire.completion(conn, index, step), self.bindings)
        if step.elapsed:
            check(step.elapsed, Long((time.monotonic_ns() - start) // 1_000_000), {}, "elapsed")
        if index in self.before:
            worker, _ = self.pending[index + 1]
            if select.select([worker], [], [], 0)[0]:
                raise Violation("worker replied or closed before the entry wait completed")
