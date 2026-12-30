"""Gate two real mongos hello responses on a pooled C selector's wait log."""

from contextlib import ExitStack, contextmanager
import select
import socketserver
import threading

from ports import available_port
import driver
import loss
from mongo80 import monitor_progress as model
from mongo80.terms import Violation
import wire


class Gates:
    def __init__(self):
        self.waiting = threading.Event()
        self.held = threading.Event()
        self.release = threading.Event()
        self.polled = threading.Event()
        self.blocked_socket = None
        self.commands = []
        self.live_monitor = None
        self.application_socket = None
        self.errors = []
        self.lock = threading.Lock()

    def blocked(self):
        with self.lock:
            sock = self.blocked_socket
            # A peer that already timed out is not a stalled monitor.
            return sock is not None and not self.release.is_set() and not select.select([sock], [], [], 0)[0]

    def snapshot(self):
        with self.lock:
            return list(self.commands)


class Monitor(socketserver.BaseRequestHandler):
    def handle(self):
        server = self.server
        state = server.gates
        self.request.settimeout(15)
        try:
            with wire.connect(server.port) as upstream:
                first = True
                while (request := loss.frame(self.request)) is not None:
                    command = loss.command(request)
                    hello = command in (None, "hello", "isMaster", "ismaster")
                    if (first and not hello) or not hello and command not in ("ping", "insert", "endSessions"):
                        raise Violation("unexpected command in monitor progress relay")
                    if not server.hold and first:
                        with state.lock:
                            if state.live_monitor is None:
                                state.live_monitor = self.request
                    if not hello and command != "endSessions":
                        with state.lock:
                            state.commands.append(command)
                            state.application_socket = self.request
                    upstream.sendall(request)
                    response = loss.frame(upstream)
                    if not response:
                        raise Violation("missing response from local router")
                    if server.hold and first and not state.release.is_set():
                        with state.lock:
                            if state.blocked_socket is not None:
                                raise Violation("second initial connection to stalled router")
                            state.blocked_socket = self.request
                            state.held.set()
                        if not state.release.wait(12):
                            raise Violation("stalled monitor was never released")
                    elif first:
                        if not state.waiting.wait(8) or not state.held.wait(8):
                            raise Violation("both discovery and selection must precede delivery")
                    if not first and hello and self.request is state.live_monitor:
                        state.polled.set()
                    self.request.sendall(response)
                    first = False
        except (OSError, ValueError, Violation) as error:
            if not (state.release.is_set() and isinstance(error, OSError)):
                state.errors.append(str(error))


@contextmanager
def relay(port, gates, hold):
    with socketserver.ThreadingTCPServer(("127.0.0.1", available_port()), Monitor) as server:
        server.port, server.gates, server.hold = port, gates, hold
        thread = threading.Thread(target=server.serve_forever, args=(0.01,))
        thread.start()
        try:
            yield server.server_address[1]
        finally:
            gates.release.set()
            server.shutdown()
            thread.join()


def observe(binary, ports, plan):
    if not model.registered(plan) or type(ports) is not tuple or len(ports) != 2 or ports[0] == ports[1] or any(
            type(p) is not int or not 0 < p <= 65535 for p in ports):
        raise ValueError("monitor progress needs two distinct local routers and an exact schedule")
    gates = Gates()
    with ExitStack() as stack:
        listeners = [stack.enter_context(relay(port, gates, i == plan.held)) for i, port in enumerate(ports)]
        hosts = ",".join(f"127.0.0.1:{p}" for p in listeners)
        uri = (f"mongodb://{hosts}/?directConnection=false&serverMonitoringMode=poll&heartbeatFrequencyMS=500"
               "&retryReads=false&retryWrites=false&serverSelectionTimeoutMS=5000&connectTimeoutMS=15000&maxPoolSize=1"
               "&socketTimeoutMS=5000")

        def capture(step, issue):
            result = issue()
            if step.command:
                with gates.lock:
                    distinct = (gates.live_monitor is not None and gates.application_socket is not None
                                and gates.live_monitor is not gates.application_socket)
                result["duringHold"] = {"waiting": gates.waiting.is_set(), "application": gates.snapshot(),
                                        "blocked": gates.blocked(), "separateSocket": distinct}
            if step.request["api"] == "mongoc_client_pool_push":
                result["progress"] = {"secondPoll": gates.polled.is_set(), "blocked": gates.blocked(),
                                      "commands": gates.snapshot()}
                gates.release.set()
            return result

        batch = list(driver.inputs(plan))
        with driver._live_calls(binary, uri, plan, batch.__getitem__, action=capture,
                                selection_wait=gates.waiting) as advance:
            rows = [advance() for _ in plan.steps]
    if gates.errors:
        raise Violation(gates.errors[0])
    return rows
