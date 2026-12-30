"""Observe polling heartbeats between two pings on a private replica member.

The observer forwards each complete frame unchanged. A separate libmongoc
process inserts through the original port and never uses the observer.
"""

from contextlib import contextmanager
import socketserver
import struct
import threading
import time

from ports import available_port
from bsoncodec import Reader
import driver
import loss
from message_codec import OP_MSG
from mongo80 import session_heartbeat as model
from mongo80.client import ClientHistory
from mongo80.terms import Violation
import wire


def body(request):
    reader = Reader(request)
    length, number, response, opcode, flags = struct.unpack("<iiiiI", reader.take(20))
    if length != len(request) or response:
        raise Violation("invalid heartbeat request header")
    if opcode == 2004:
        if (reader.cstring("namespace") != "admin.$cmd" or reader.number("i") != 0
                or reader.number("i") != -1):
            raise Violation("unexpected monitoring OP_QUERY")
    elif opcode != OP_MSG or flags != 0 or reader.take(1) != b"\0":
        raise Violation("expected polling OP_MSG")
    doc = reader.document()
    if reader.pos != reader.end:
        raise Violation("unexpected additional command section")
    return number, opcode, doc


class Connection(socketserver.BaseRequestHandler):
    def handle(self):
        server = self.server
        self.request.settimeout(10)
        try:
            with wire.connect(server.port) as upstream:
                first = True
                while (request := loss.frame(self.request)) is not None:
                    number, opcode, doc = body(request)
                    name = next(iter(doc), None)
                    hello = name in ("hello", "isMaster", "ismaster")
                    if (first and not hello) or not hello and name not in ("ping", "endSessions"):
                        raise Violation("unexpected command on heartbeat client")
                    with server.changed:
                        interval = server.armed and not first and hello
                        if interval and server.heartbeat is not None:
                            # This polling monitor must have processed the previous reply
                            # before it can start the following exchange.
                            server.following = True
                            server.changed.notify_all()
                        if name == "ping":
                            server.armed = False
                        if hello and not first and "$clusterTime" in doc:
                            server.sent_time = True
                    first = False
                    upstream.sendall(request)
                    response = loss.frame(upstream)
                    if response is None:
                        raise Violation("monitor closed without replying")
                    decode = wire.query_reply if opcode == 2004 else wire.reply
                    reply = decode(response, number)
                    self.request.sendall(response)
                    if interval:
                        with server.changed:
                            if server.armed and server.heartbeat is None:
                                server.heartbeat = {k: reply[k] for k in ("ok", "$clusterTime") if k in reply}
                                server.changed.notify_all()
        except (OSError, ValueError, Violation) as error:
            with server.changed:
                server.errors.append(error)
                server.changed.notify_all()


@contextmanager
def relay(port):
    if type(port) is not int or not 0 < port < 65536:
        raise ValueError("one private heartbeat port required")
    with socketserver.ThreadingTCPServer(("127.0.0.1", available_port()), Connection) as server:
        server.port = port
        server.changed = threading.Condition()
        server.armed = server.sent_time = server.following = False
        server.heartbeat = None
        server.errors = []
        thread = threading.Thread(target=server.serve_forever, args=(0.02,))
        thread.start()
        try:
            yield server
        finally:
            server.shutdown()
            thread.join()
    if server.errors:
        raise ValueError(f"heartbeat observer failed: {server.errors[0]}")


def observe(binary, port, plan):
    pooled = model.pooled(plan)
    batch = list(driver.inputs(plan))
    with relay(port) as server:
        uri = (f"mongodb://127.0.0.1:{server.server_address[1]}/?directConnection=true&serverMonitoringMode=poll"
               f"&heartbeatFrequencyMS={model.INTERVAL}&retryWrites=false&retryReads=false"
               "&serverSelectionTimeoutMS=5000&socketTimeoutMS=5000")

        advanced = False

        def action(step, issue):
            nonlocal advanced
            if model.ADVANCE in step.rules:
                writer = ClientHistory("driver-advance_clock", (step,), "replica")
                result, = driver.invoke(binary, port, writer)
                advanced = True
                with server.changed:
                    server.armed = True
                    if pooled:
                        if not server.changed.wait_for(lambda: server.following or server.errors, timeout=6):
                            raise Violation("monitor did not finish a complete post-insert heartbeat")
                if not pooled:
                    # A single client polls during the next server selection.
                    time.sleep((model.INTERVAL + 50) / 1000)
                return result
            result = issue()
            if advanced and step.command == "ping":
                with server.changed:
                    result["heartbeat"] = {"sentClusterTime": server.sent_time, "reply": server.heartbeat}
            return result

        with driver._live_calls(binary, uri, plan, batch.__getitem__, action=action, heartbeat_pool=pooled) as next_call:
            return [next_call() for _ in plan.steps]
