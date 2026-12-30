"""Apply reviewed greeting or command faults to one loopback application."""

from contextlib import contextmanager
import socketserver
import struct
import threading

from ports import available_port
import bsoncodec
import loss
import monitor_relay
from mongo80 import pool_events, pool_prose, pool_supplement
from mongo80.terms import Violation
import wire


def greeting(message, app=None):
    # Polling clients can use legacy OP_QUERY for their first hello.
    size, _, previous, opcode, flags = struct.unpack_from("<iiiiI", message)
    if size != len(message) or previous:
        raise Violation("invalid pool handshake")
    if opcode == 2004:
        reader = bsoncodec.Reader(message)
        reader.take(20)
        if (flags not in (0, 4) or reader.cstring("handshake database") != "admin.$cmd"
                or reader.number("i") != 0 or reader.number("i") != -1):
            raise Violation("unexpected pool handshake options")
        body = reader.document()
        if reader.pos != reader.end:
            raise Violation("unexpected pool handshake suffix")
    elif opcode == wire.OP_MSG and not flags and message[20] == 0:
        body = bsoncodec.decode(message[21:])
    else:
        raise Violation("expected uncompressed polling handshake")
    name = next(iter(body), None)
    if name not in ("hello", "isMaster", "ismaster") or body[name] != 1:
        raise Violation("expected a greeting on the new pool socket")
    if app is not None and body.get("client", {}).get("application") != {"name": app}:
        raise Violation("wrong pool application")


class Schedule:
    def __init__(self, program):
        step, = program.steps
        self.request = step.request
        self.verb = step.command
        self.app = self.request["options"].get("appname")
        self.armed = "skip" in self.request
        self.skipped = self.applied = 0
        self.lock = threading.Lock()
        self.started = threading.Event()
        self.errors = []

    def application(self, name):
        if self.verb != "hello" and name == self.verb:
            self.started.set()

    def next_fault(self, name="hello"):
        with self.lock:
            if name != self.request.get("intercept", "hello"):
                return None
            if not self.armed or self.applied == self.request.get("times"):
                return None
            if self.skipped < self.request.get("skip", 0):
                self.skipped += 1
                return None
            self.applied += 1
            return self.request["fault"]

    def enable(self, value):
        with self.lock:
            self.armed = value


def overloaded(msg, request, sequence):
    from driver_model import reply
    size, _, previous, opcode, flags = struct.unpack_from("<iiiiI", msg)
    if size != len(msg) or previous or opcode != wire.OP_MSG or flags or msg[20] != 0:
        raise Violation("expected an ordinary find in the overload scenario")
    body = bsoncodec.decode(msg[21:])
    if (body.get("find") != request["collection"] or body.get("$db") != request["database"]
            or body.get("filter") != request["query"]):
        raise Violation("unexpected overload find")
    fault = request["fault"]
    return reply(msg, sequence, {"ok": 0.0, "code": fault["errorCode"],
                                 "errorLabels": fault["errorLabels"], "errmsg": "controlled find error"})


class Connection(socketserver.BaseRequestHandler):
    def handle(self):
        schedule = self.server.schedule
        self.request.settimeout(15)
        try:
            with wire.connect(self.server.port) as upstream:
                first = True
                while (msg := loss.frame(self.request)) is not None:
                    name = loss.command(msg)
                    if first or name in (None, "isMaster", "ismaster", "hello"):
                        greeting(msg, schedule.app if first else None)
                        first = False
                        fault = schedule.next_fault()
                    else:
                        schedule.application(name)
                        fault = schedule.next_fault(name)
                    if fault:
                        if "errorLabels" in fault:
                            self.request.sendall(overloaded(msg, schedule.request, schedule.applied))
                            continue
                        if "errorCode" in fault:
                            self.request.sendall(monitor_relay.error_reply(msg, fault["errorCode"]))
                            return
                        if fault.get("closeConnection"):
                            return
                        monitor_relay.delay(fault["blockTimeMS"])
                    upstream.sendall(msg)
                    response = loss.frame(upstream)
                    if response is None:
                        raise Violation("missing upstream pool response")
                    self.request.sendall(response)
        except (ConnectionResetError, BrokenPipeError):
            # A client cancels its own timed out checks and interrupted work.
            return
        except (OSError, Violation, ValueError) as error:
            with schedule.lock:
                schedule.errors.append(error)


@contextmanager
def relay(port, plan):
    if (type(port) is not int or not 0 < port < 65536 or type(plan) is not pool_events.Program
            or plan not in pool_events.histories() + pool_supplement.recoveries()
            + [pool_supplement.retries(), pool_prose.setup_error()]):
        raise ValueError("expected a reviewed pool schedule and a private port")
    schedule = Schedule(plan)
    with socketserver.ThreadingTCPServer(("127.0.0.1", available_port()), Connection) as server:
        server.port = port
        server.schedule = schedule
        thread = threading.Thread(target=server.serve_forever, args=(0.025,))
        thread.start()
        try:
            yield server.server_address[1], schedule
        finally:
            server.shutdown()
            thread.join()
    if schedule.errors:
        raise Violation(f"pool adapter failed: {schedule.errors[0]}")
