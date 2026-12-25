"""Serve only the pinned test zone on an isolated loopback network."""

from contextlib import contextmanager, ExitStack
from pathlib import Path
import socket
import socketserver
from threading import Lock, Thread

import sources


HOST = "127.0.0.1"


def isolated():
    """Check the container network before resolving any service names."""
    if ([name for _, name in socket.if_nameindex()] != ["lo"] or
            Path("/etc/resolv.conf").read_bytes() != (sources.HOME / "dns-resolv.conf").read_bytes() or
            Path("/etc/resolv.conf").read_text().splitlines() !=
            ["nameserver 127.0.0.1", "options timeout:1 attempts:1 ndots:1"]):
        raise ValueError("DNS validation requires the isolated mongodb_container.sh invocation")


def wire_record(row):
    if row["kind"] == "SRV":
        return f'0 0 {row["port"]} {row["target"]}.'
    if row["kind"] == "TXT":
        return " ".join(f'"{s}"' for s in row["strings"])
    if row["kind"] != "A" or row["address"] != HOST:
        raise ValueError("expected a published loopback address")
    return HOST


class Zone:
    def __init__(self, records):
        self.records = records
        self.lock = Lock()
        self.queries = []
        self.errors = []
        self.second_port = False

    def reset(self, second_port):
        with self.lock:
            self.queries.clear()
            self.second_port = second_port

    def snapshot(self):
        with self.lock:
            return self.queries.copy()

    def reply(self, packet, transport):
        import dns.flags
        import dns.message
        import dns.rdatatype
        import dns.rrset

        query = dns.message.from_wire(packet)
        question, = query.question
        name = question.name.to_text(omit_final_dot=True).lower()
        kind = dns.rdatatype.to_text(question.rdtype)
        response = dns.message.make_response(query)
        response.flags |= dns.flags.AA
        with self.lock:
            self.queries.append((name, kind, transport))
            rows = [r for r in self.records.get(name, ()) if r["kind"] == kind]
            if self.second_port and kind == "SRV" and name == "_customname._tcp.test22.test.build.10gen.cc":
                rows.append({**rows[0], "port": 27018})
        if rows:
            response.answer.append(dns.rrset.from_text(question.name, min(r["ttl"] for r in rows), "IN", kind,
                                                       *(wire_record(r) for r in rows)))
        return response.to_wire()


class UDP(socketserver.BaseRequestHandler):
    def handle(self):
        data, connection = self.request
        connection.sendto(self.server.zone.reply(data, "udp"), self.client_address)


class TCP(socketserver.StreamRequestHandler):
    def handle(self):
        self.connection.settimeout(5)
        while size := self.rfile.read(2):
            data = self.rfile.read(int.from_bytes(size, "big"))
            response = self.server.zone.reply(data, "tcp")
            self.wfile.write(len(response).to_bytes(2, "big") + response)


@contextmanager
def serve(records):
    isolated()
    zone = Zone(records)
    with ExitStack() as stack:
        for cls, handler in ((socketserver.UDPServer, UDP), (socketserver.ThreadingTCPServer, TCP)):
            server = stack.enter_context(cls((HOST, 53), handler))
            server.zone = zone
            server.handle_error = lambda *_: zone.errors.append("DNS fixture request failed")
            thread = Thread(target=server.serve_forever, args=(0.03,))
            thread.start()
            stack.callback(thread.join)
            stack.callback(server.shutdown)
        yield zone
    if zone.errors:
        raise RuntimeError(zone.errors[0])
