"""Run one pinned C driver against a closed, precompiled protocol script."""

from contextlib import ExitStack, contextmanager
from datetime import datetime, timezone
import select
import socketserver
import struct
import tempfile
import threading
import time

from ports import available_port
import bsoncodec
import client_frames
import contract
import contract_export
import driver
import driver_tail
import grid_indices
import loss
import peer_calls
from mongo80 import bulk_cleanup
from mongo80 import bulk_failures, bulk_handles, client_batches, client_commit, client_exhaust, collection_bulk, estimated
from mongo80 import api_peer, client_metadata, monitored_concern, private_events, silent_hints, write_responses
from mongo80 import index_controls
from mongo80 import session_sweep
from mongo80 import client_errors, grid_partial, grid_removal, grid_streams, heartbeat_outage, private_logs, selection_outage
from mongo80 import grid_rejection
from mongo80 import implicit_reads, retry_errors, runner_cases
from mongo80 import retry_clocks
from mongo80 import session_isolation
from mongo80 import idle_connection
from mongo80 import stream_fallback
from mongo80 import retry_selection
from mongo80.terms import Contains, Violation, check
import run as deployments
import sources
import targets
from wire import answer as reply


def verify_batch(message, event, limits, bindings=None):
    if len(message) > limits["maxMessageSizeBytes"]:
        raise Violation("insert exceeds advertised message limit")
    reader = bsoncodec.Reader(message)
    size, _, previous, opcode, flags = struct.unpack("<iiiiI", reader.take(20))
    if size != len(message) or previous or opcode != 2013 or flags:
        raise Violation("invalid acknowledged OP_MSG header")
    body = sequence = None
    while reader.pos < reader.end:
        kind = reader.number("B")
        if kind == 0 and body is None:
            body = reader.document()
        elif kind == 1 and sequence is None:
            length = reader.number("i")
            sequence = bsoncodec.Reader(reader.take(length - 4))
        else:
            raise Violation("expected one body and one sequence")
    if not body or next(iter(body)) != "insert" or sequence is None:
        raise Violation("missing insert body or documents sequence")
    if sequence.cstring("sequence") != "documents":
        raise Violation("wrong sequence name")
    expected = event["command"]
    fields = {k: v for k, v in expected.fields.items() if k != "documents"}
    fields["$db"] = event["database"]
    pending = {} if bindings is None else dict(bindings)
    check(Contains(fields, ("documents", *expected.absent)), body, pending, "insert")
    documents = expected.fields["documents"]
    if not 0 < len(documents) <= limits["maxWriteBatchSize"]:
        raise Violation("batch outside advertised count")
    for index, row in enumerate(documents):
        encoded = bsoncodec.encode(row)
        if len(encoded) > limits["maxBsonObjectSize"] or sequence.take(len(encoded)) != encoded:
            raise Violation(f"wrong document bytes at index {index}")
    if sequence.pos != sequence.end:
        raise Violation("unexpected documents after batch")
    if bindings is not None:
        bindings.update(pending)


def verify_bulk(message, event, limits, bindings):
    verify_sequences(message, event, limits, bindings, "bulkWrite", {"ops", "nsInfo"})


def verify_sequences(message, event, limits, bindings, verb, names, *, flags_required=0, inspect_indices=False):
    """Check the section boundary before reconstructing the started event."""
    if inspect_indices and (verb != "delete" or names != {"deletes"} or flags_required):
        raise ValueError("index observation requires acknowledged GridFS deletes")
    if not message or len(message) < 26 or len(message) > limits["maxMessageSizeBytes"]:
        raise Violation("invalid write request size")
    reader = bsoncodec.Reader(message)
    size, _, previous, opcode, flags = struct.unpack("<iiiiI", reader.take(20))
    if size != len(message) or previous or opcode != 2013 or flags != flags_required:
        raise Violation("invalid write OP_MSG header")
    body, sequences = None, {}
    while reader.pos < reader.end:
        kind = reader.number("B")
        if kind == 0 and body is None:
            body = reader.document()
        elif kind == 1:
            length = reader.number("i")
            decode = grid_indices.RevisionReader if inspect_indices else bsoncodec.Reader
            section = decode(reader.take(length - 4))
            name = section.cstring("sequence")
            if name not in names or name in sequences:
                raise Violation("unexpected write sequence")
            rows = sequences[name] = []
            while section.pos < section.end:
                start = section.pos
                rows.append(section.document())
                if section.pos - start > limits["maxBsonObjectSize"] or len(rows) > limits["maxWriteBatchSize"]:
                    raise Violation("write document or batch too large")
            if inspect_indices:
                section.verify(1)
        else:
            raise Violation("expected one write body and named sequences")
    if (not body or next(iter(body)) != verb or event["name"] != verb
            or set(sequences) != names or set(body).intersection(sequences)):
        raise Violation("invalid write section names")
    expected = event["command"]
    check(Contains({**expected.fields, "$db": event["database"]}, expected.absent),
          {**body, **sequences}, bindings, verb)


def verify_hint_write(message, event, limits):
    verb = event["name"]
    sections = {"update": {"updates"}, "delete": {"deletes"}, "findAndModify": set()}
    if verb not in sections:
        raise Violation("unsupported unacknowledged write")
    verify_sequences(message, event, limits, {}, verb, sections[verb], flags_required=2)


def verify_command(message, event, limits, bindings, names):
    name = event["name"]
    if not message or len(message) < 26 or len(message) > limits["maxMessageSizeBytes"]:
        raise Violation(f"missing or invalid {name} request")
    length, _, previous, opcode, flags = struct.unpack_from("<iiiiI", message)
    if length != len(message) or previous or opcode != 2013 or flags or message[20] != 0:
        raise Violation(f"invalid {name} frame")
    body = bsoncodec.decode(message[21:])
    if name not in names or next(iter(body), None) != name:
        raise Violation(f"expected {name} on peer socket")
    pattern = event["command"]
    check(Contains({**pattern.fields, "$db": event["database"]}, pattern.absent), body, bindings, name)
    return body


def clock_fields(body):
    return {k: body[k] for k in ("$clusterTime", "readConcern") if k in body}


def clock_exchange(peer, message, event):
    # Keep both interpretations on identical inputs, replies and connections.
    # Compare the disputed fields to their APM counterparts after all calls.
    shape = event["command"]
    fields = {k: v for k, v in shape.fields.items() if k not in ("$clusterTime", "readConcern")}
    absent = tuple(k for k in shape.absent if k not in ("$clusterTime", "readConcern"))
    observed = verify_command(message, {**event, "command": Contains(fields, absent)},
                              peer.limits, peer.bindings, ("find", "endSessions"))
    if event["name"] == "find":
        peer.clock_reads.append((struct.unpack_from("<i", message, 4)[0], clock_fields(observed)))


def clock_events(observations, reads):
    from mongo80.terms import same_pattern
    actual = [clock_fields(event["command"]) for row in observations
              for event in row["events"] if event["name"] == "find"]
    if len(reads) != 3 or len({request for request, _ in reads}) != 3:
        raise Violation("expected separate request IDs for both attempts and the later read")
    if not same_pattern(actual, [fields for _, fields in reads]):
        raise Violation("retry clocks differ between requests and command events")


def verify_transaction(message, event, limits, bindings):
    if event["name"] == "insert":
        verify_batch(message, event, limits, bindings)
    else:
        verify_command(message, event, limits, bindings, ("commitTransaction", "endSessions"))


def verify_cursor_request(message, turn):
    if message is None or len(message) < 26 or turn.request is None:
        raise Violation("missing or unexpected explicit cursor request")
    length, _, previous, opcode, flags = struct.unpack_from("<iiiiI", message)
    name = turn.request["name"]
    if length != len(message) or previous or opcode != 2013 or message[20] != 0:
        raise Violation(f"invalid {name} header")
    if flags & turn.flag_mask != turn.flags:
        raise Violation(f"{name} flags {flags:#x} violate required bits {turn.flags:#x} under {turn.flag_mask:#x}")
    body = bsoncodec.decode(message[21:])
    if next(iter(body), None) != name:
        raise Violation(f"expected {name} on cursor socket")
    pattern = turn.request["command"]
    check(Contains({**pattern.fields, "$db": turn.request["database"]}, pattern.absent), body, {}, name)


class PeerMismatch(Violation):
    """Which part of a private exchange failed, without retaining wire data."""

    def __init__(self, reason, phase, prior):
        super().__init__(str(reason))
        self.position = {"phase": phase, "prior": prior}
        self.calls = None


def cursor_exchange(sock, script):
    previous = None
    sent = pushed = 0
    for seq, turn in enumerate(script, 2):
        if turn.request is None:
            if previous is None:
                raise Violation("no preceding reply for push")
            if select.select([sock], [], [], 0)[0]:
                raise Violation("client sent or closed while a continuation was due")
            source = previous
            pushed += 1
        else:
            if previous is not None:
                raise Violation("request during continuation")
            source = loss.frame(sock)
            try:
                verify_cursor_request(source, turn)
            except Violation as error:
                raise PeerMismatch(error, "request", seq - 2) from error
            sent += 1
        data = reply(source, seq, turn.reply, more=turn.more)
        sock.sendall(data)
        previous = data if turn.more else None
    if previous is not None:
        raise Violation("unterminated cursor script")
    return sent, pushed


class Peer(socketserver.BaseRequestHandler):
    """Synchronous, single-client server. It has no connection to a database."""

    def handle(self):
        peer = self.server
        peer.connections += 1
        self.request.settimeout(10)
        checking_request = False
        try:
            handshake, limits, script = peer.handshake, peer.limits, peer.script
            if peer.connections == 1:
                if peer.reconnect:
                    script = script[:peer.reconnect["after"]]
            elif peer.connections == 2 and peer.reconnect and peer.received == peer.reconnect["after"]:
                handshake, limits = peer.reconnect["handshake"], peer.reconnect["limits"]
                script = script[peer.received:]
            else:
                raise peer_calls.RejectedConnection(getattr(peer, "active", None))
            first = loss.frame(self.request)
            if not first:
                raise Violation("missing handshake")
            try:
                check(handshake, client_frames.greeting(first, metadata=peer.metadata or peer.logs), {}, "greeting")
            except Violation as error:
                if peer.connections == 1:
                    raise PeerMismatch(error, "handshake", 0) from error
                raise
            legacy = handshake.fields["opcode"] == 2004
            self.request.sendall(reply(first, 1, limits, greeting=legacy))
            if peer.exhaust:
                peer.received, peer.pushed = cursor_exchange(self.request, script)
            else:
                for number, (event, result) in enumerate(script, 2):
                    message = loss.frame(self.request)
                    if message is None:
                        raise Violation(f"missing {event['name']} request {number - 1}")
                    checking_request = True
                    if peer.implicit_read:
                        verify_command(message, event, limits, peer.bindings, ("find", "endSessions"))
                    elif peer.storage_error:
                        verify_command(message, event, limits, peer.bindings, ("findandmodify", "endSessions"))
                    elif peer.session_script:
                        verify_transaction(message, event, limits, peer.bindings)
                    elif peer.visibility:
                        verify_command(message, event, limits, peer.bindings, private_events.PRIVATE + private_events.HELLO)
                    elif peer.metadata:
                        verify_command(message, event, limits, peer.bindings, ("ping",))
                    elif peer.versioned:
                        verify_command(message, event, limits, peer.bindings,
                                       ("ping", "testVersion2", "testDeprecationInVersion2"))
                    elif peer.estimate:
                        verify_command(message, event, limits, peer.bindings, ("count",))
                    elif peer.index_pages:
                        verify_command(message, event, limits, peer.bindings, ("listIndexes", "getMore"))
                    elif peer.retirement:
                        verify_command(message, event, limits, peer.bindings, ("ping", "endSessions"))
                    elif peer.isolation:
                        verify_command(message, event, limits, peer.bindings, ("find", "endSessions"))
                    elif peer.retry_clocks:
                        clock_exchange(peer, message, event)
                    elif peer.idle:
                        verify_command(message, event, limits, peer.bindings, ("find", "ping"))
                    elif peer.stream_fallback:
                        verify_command(message, event, limits, peer.bindings,
                                       ("aggregate", "find", "getMore", "killCursors", "endSessions"))
                    elif peer.bulk_cleanup and event["name"] != "bulkWrite":
                        verify_command(message, event, limits, peer.bindings, ("getMore", "killCursors"))
                    elif peer.bulk or peer.bulk_cleanup:
                        verify_bulk(message, event, limits, peer.bindings)
                    elif peer.grid:
                        if event["name"] == "delete":
                            verify_sequences(message, event, limits, peer.bindings, "delete", {"deletes"},
                                             inspect_indices=peer.inspect_indices)
                        elif event["name"] == "insert":
                            verify_sequences(message, event, limits, peer.bindings, "insert", {"documents"})
                        else:
                            verify_command(message, event, limits, peer.bindings, ("listIndexes", "createIndexes", "find"))
                    elif peer.write_error:
                        verb = event["name"]
                        section = {"insert": "documents", "update": "updates", "delete": "deletes"}[verb]
                        verify_sequences(message, event, limits, peer.bindings, verb, {section})
                    elif peer.silent_hint:
                        verify_hint_write(message, event, limits)
                    else:
                        verify_batch(message, event, limits)
                    checking_request = False
                    peer.received += 1
                    if peer.silent_hint:
                        if result is not None:
                            raise Violation("unexpected response on an unacknowledged script")
                        continue
                    if (peer.estimate or peer.logs or peer.idle) and result is None:
                        return
                    self.request.sendall(reply(message, number, result))
            extra = loss.frame(self.request)
            if extra is not None:
                name = loss.command(extra)
                reason = f"unexpected {name} after permitted batch {peer.received}"
                if not peer.reconnect and not peer.session_script:
                    raise PeerMismatch(reason, "extra", peer.received + peer.pushed)
                raise Violation(reason)
        except (OSError, Violation, ValueError, struct.error) as error:
            if checking_request and type(error) is Violation and not peer.session_script:
                error = PeerMismatch(error, "request", peer.received)
            if type(error) is PeerMismatch and not peer.errors:
                peer.interrupted = getattr(peer, "active", None)
            peer.errors.append(error)


class Unreachable(socketserver.BaseRequestHandler):
    """Accept only a handshake with the expected application name. Never send a reply."""

    def handle(self):
        self.request.settimeout(4)
        try:
            message = loss.frame(self.request)
            if not message:
                raise Violation("empty discovery request")
            check(self.server.handshake, client_frames.greeting(message, metadata=True), {}, "greeting")
            self.server.closed += 1
        except (OSError, Violation, ValueError, struct.error) as error:
            self.server.errors.append(str(error))


@contextmanager
def closed_seed(case):
    with socketserver.TCPServer(("127.0.0.1", available_port()), Unreachable) as peer:
        peer.handshake = case.greeting()
        peer.closed, peer.errors = 0, []
        server = threading.Thread(target=peer.serve_forever, args=(0.01,))
        server.start()
        try:
            yield peer
        finally:
            peer.shutdown()
            server.join()
        if peer.errors:
            raise Violation(peer.errors[0])
        if select.select([peer], [], [], 0)[0]:
            raise Violation("incomplete greeting closures")


class CallMismatch(Violation):
    """First failed call predicate after a complete observation stream was decoded."""

    def __init__(self, n, step, reason, tail):
        super().__init__(str(reason))
        self.position = driver_tail.position(n, step)
        self.tail = tail


def check_calls(plan, values):
    if len(values) != len(plan.steps):
        raise Violation("incomplete private driver observations")
    bindings = {}
    for n, (step, value) in enumerate(zip(plan.steps, values, strict=True), 1):
        try:
            check(step.expect, value, bindings, f"{step.request['api']}[{n}]")
        except Violation as error:
            tail = driver_tail.diagnose(plan, n, values, bindings)
            raise CallMismatch(n, step, error, tail) from error
    return bindings


def unreachable(binary, case, plan, replies):
    if case not in (*selection_outage.CASES, *heartbeat_outage.CASES) or (plan, replies) != case.compile():
        raise Violation("unreviewed discovery failure")
    count = case.seeds if isinstance(case, heartbeat_outage.Case) else 1
    with ExitStack() as sockets:
        peers = [sockets.enter_context(closed_seed(case)) for _ in range(count)]
        ports = tuple(p.server_address[1] for p in peers)
        observations = driver.invoke(binary, ports[0] if len(ports) == 1 else ports, plan)
    closed = sum(p.closed for p in peers)
    if not closed:
        raise Violation("missing greeting closure")
    check_calls(plan, observations)
    return {"greetingsClosed": closed}


class SelectionBoundary(socketserver.BaseRequestHandler):
    """Permit one application command only when initial selection succeeds."""

    def handle(self):
        peer = self.server
        self.request.settimeout(4)
        try:
            msg = loss.frame(self.request)
            if not msg:
                raise Violation("empty selection greeting")
            hello = client_frames.greeting(msg, metadata=True)
            if peer.dispatched or not peer.case.previous:
                # The application connection is gone. Any further connection
                # may issue a greeting but never gets a selectable server.
                peer.closed += 1
                return
            check(peer.case.greeting(), hello, {}, "greeting")
            limits = peer.case.hello()
            self.request.sendall(reply(msg, 1, limits, greeting=True))
            command = loss.frame(self.request)
            event, = peer.plan.steps[0].expect.fields["events"]
            verb = peer.case.verb
            if verb in retry_selection.READS:
                verify_command(command, event, limits, peer.bindings, (verb,))
            else:
                field = {"insert": "documents", "delete": "deletes", "update": "updates"}[verb]
                verify_sequences(command, event, limits, peer.bindings, verb, {field})
            peer.dispatched += 1
            self.request.sendall(reply(command, 2, peer.failure))
        except (OSError, Violation, ValueError, TypeError, struct.error) as error:
            peer.errors.append(str(error))


def selection_boundary(binary, case, plan, replies):
    from mongo80.terms import same_pattern
    if case not in retry_selection.CASES or not same_pattern((plan, replies), case.compile()):
        raise Violation("unregistered selection boundary")
    with socketserver.TCPServer(("127.0.0.1", available_port()), SelectionBoundary) as peer:
        peer.case, peer.plan = case, plan
        peer.failure = replies[0] if replies else None
        peer.dispatched = peer.closed = 0
        peer.bindings, peer.errors = {}, []
        server = threading.Thread(target=peer.serve_forever, args=(0.01,))
        server.start()
        try:
            uri = driver.connection_string(peer.server_address[1], plan, None)
            batch = list(driver.inputs(plan))
            with driver._live_calls(binary, uri, plan, batch.__getitem__) as advance:
                observed = advance()
                # Do not count discovery triggered by cleanup as a retry.
                closed = peer.closed
        finally:
            peer.shutdown()
            server.join()
        if peer.errors:
            raise Violation(peer.errors[0])
        if select.select([peer], [], [], 0)[0]:
            raise Violation("unprocessed selection connection")
        if peer.dispatched != int(case.previous) or bool(closed) != (not case.previous or case.enabled):
            raise Violation(f"unexpected selection counts {peer.dispatched} sent, {closed} closed")
        if peer.bindings != check_calls(plan, [observed]):
            raise Violation("selection session did not match the command observer")
        return {"requests": peer.dispatched, "greetingsClosed": closed}


def idle_reads(binary, port, plan, case, replies):
    if case not in idle_connection.CASES or (plan, replies) != case.compile():
        raise Violation("unregistered idle selection script")
    uri = driver.connection_string(port, plan, None)
    if case.interval is not None:
        uri += f"&socketCheckIntervalMS={case.interval}"
    batch = list(driver.inputs(plan))
    with driver._live_calls(binary, uri, plan, batch.__getitem__) as advance:
        before = case.parameters["afterCall"]
        previous = [advance() for _ in range(before)]
        start = time.monotonic_ns()
        time.sleep(idle_connection.DELAY / 1000)
        elapsed = (time.monotonic_ns() - start) // 1000000
        if not idle_connection.DELAY <= elapsed < 2500:
            raise Violation("invalid idle selection delay")
        return previous + [advance() for _ in plan.steps[before:]]


def exercise(binary, case, plan, replies):
    if isinstance(case, retry_selection.Case):
        return selection_boundary(binary, case, plan, replies)
    if isinstance(case, (selection_outage.Case, heartbeat_outage.Case)):
        return unreachable(binary, case, plan, replies)
    events = [e for step in plan.steps for e in step.expect.fields["events"]]
    with socketserver.TCPServer(("127.0.0.1", available_port()), Peer) as peer:
        peer.exhaust = isinstance(case, client_exhaust.Case)
        peer.transaction = isinstance(case, client_commit.Case)
        peer.concern = isinstance(case, monitored_concern.Case)
        peer.implicit_read = isinstance(case, implicit_reads.Case)
        peer.storage_error = isinstance(case, retry_errors.Case)
        peer.session_script = peer.transaction or peer.concern or peer.implicit_read or peer.storage_error
        peer.versioned = isinstance(case, api_peer.Case)
        peer.metadata = isinstance(case, client_metadata.Case)
        peer.logs = isinstance(case, private_logs.Case)
        peer.visibility = isinstance(case, private_events.Case) or peer.logs
        peer.handshake = client_batches.greeting(case)
        peer.reconnect = case.reconnect() if hasattr(case, "reconnect") else None
        peer.estimate = isinstance(case, estimated.Case)
        peer.index_pages = isinstance(case, index_controls.Case)
        peer.retirement = isinstance(case, session_sweep.Case)
        peer.isolation = isinstance(case, session_isolation.Case)
        peer.retry_clocks = isinstance(case, retry_clocks.Case)
        peer.idle = isinstance(case, idle_connection.Case)
        peer.stream_fallback = isinstance(case, stream_fallback.Case)
        peer.clock_reads = []
        peer.inspect_indices = case is grid_removal.DIAGNOSTIC
        if peer.inspect_indices:
            grid_indices.registered(plan, replies)
        peer.grid = peer.inspect_indices or isinstance(
            case, (grid_removal.Case, grid_streams.Case, grid_partial.Case, grid_rejection.Case))
        peer.bulk = isinstance(case, bulk_failures.Case)
        peer.bulk_cleanup = isinstance(case, bulk_cleanup.Case)
        peer.write_error = isinstance(case, (write_responses.Case, client_errors.Case))
        peer.silent_hint = isinstance(case, silent_hints.Case)
        peer.bindings = {}
        scripted = peer.exhaust or peer.session_script or peer.visibility or peer.idle
        peer.script = replies if scripted else list(zip(events, replies, strict=True))
        peer.limits = case.hello()
        peer.errors = []
        peer.active = peer.interrupted = None
        scope = peer_calls.selected(case, plan, replies)
        peer.connections = peer.received = peer.pushed = 0
        server = threading.Thread(target=peer.serve_forever, args=(0.01,))
        server.start()
        try:
            try:
                if peer.inspect_indices:
                    observations = driver.invoke(binary, peer.server_address[1], plan, removal_peer=peer)
                elif peer.idle:
                    observations = idle_reads(binary, peer.server_address[1], plan, case, replies)
                elif scope is None:
                    observations = driver.invoke(binary, peer.server_address[1], plan)
                else:
                    observations = peer_calls.invoke(binary, peer, plan, scope)
            finally:
                peer.shutdown()
                server.join()
        except driver.MalformedReply as bad:
            if peer.errors:
                if type(peer.errors[0]) is PeerMismatch:
                    raise peer.errors[0] from bad
                raise Violation(f"peer request: {peer.errors[0]}. Callback: {bad}") from bad
            raise
        if peer.metadata and select.select([peer], [], [], 0)[0]:
            raise Violation("additional connection queued during metadata update")
    if peer.errors:
        if type(peer.errors[0]) is PeerMismatch:
            if peer_calls.same_interruption(peer):
                failure = peer.errors[0]
                failure.calls = peer_calls.diagnose(plan, scope, failure.position, peer.interrupted, observations,
                                                    refused=len(peer.errors) - 1)
            raise peer.errors[0]
        raise Violation(peer.errors[0])
    expected = len(replies) if peer.idle else len(events) + int(peer.session_script)
    if peer.connections != 1 + int(bool(peer.reconnect)) or peer.received + peer.pushed != expected:
        raise Violation("incomplete driver conversation")
    if peer.retry_clocks:
        clock_events(observations, peer.clock_reads)
    bindings = check_calls(plan, observations)
    if peer.idle:
        return {"handshakes": peer.connections, "requests": peer.received, "events": len(events)}
    if peer.retry_clocks:
        if not bindings or peer.bindings != bindings:
            raise Violation("logical session differs between the retry and command events")
        return {"requests": peer.received, "attempts": 2, "reads": len(peer.clock_reads)}
    if peer.stream_fallback:
        if set(bindings) != {"monitorSession"} or bindings != peer.bindings:
            raise Violation("live cursor session differs between peer and command events")
        return {"requests": peer.received, "events": len(events)}
    if peer.retirement or peer.isolation:
        if not bindings or bindings != peer.bindings:
            raise Violation("session identifiers differ between the peer and the command events")
        return {"requests": peer.received, "identities": len(bindings)}
    if peer.storage_error:
        if len(bindings) != 1 or bindings != peer.bindings:
            raise Violation("session differs between the storage error command and the application handle")
        return {"requests": peer.received, "attempts": len(events)}
    if peer.concern or peer.implicit_read:
        if peer.bindings != {"logical": bindings["logical"]}:
            raise Violation("retry session differs from the command callback")
        return {"requests": peer.received, "connections": peer.connections, "attempts": len(events)}
    if peer.transaction:
        if len(bindings) != 1 or bindings != peer.bindings:
            raise Violation("logical session on the wire differs from the application handle")
        return {"requests": peer.received, "commits": len(case.commits),
                "attempts": sum(e["name"] == "insert" for e in events)}
    if peer.exhaust:
        return {"requests": peer.received, "pushedReplies": peer.pushed, "events": len(events)}
    if isinstance(case, grid_rejection.Case) and bindings != peer.bindings:
        raise Violation("chunk ids in insert events differ from the sent chunks")
    if peer.versioned or peer.visibility or peer.metadata or peer.grid or peer.index_pages:
        return {"handshakes": peer.connections, "requests": peer.received}
    if peer.estimate:
        return {"requests": peer.received, "dropped": int(case.close)}
    if peer.silent_hint:
        return {"requests": peer.received, "replies": 0}
    if peer.write_error:
        return {"requests": peer.received, "errorReplies": len(replies)}
    if peer.bulk_cleanup:
        if set(bindings) != {f"bulkRequest{i}" for i in range(3)} or peer.bindings:
            raise Violation("missing bulk request identifier pair")
        return {"requests": peer.received, "events": len(events)}
    if peer.bulk:
        if bindings != peer.bindings:
            raise Violation("generated identifier in event differs from sent operation")
        return {"requests": peer.received, "generatedIds": len(bindings)}
    return {"batches": peer.received, "inputs": case.count}


def local_plans():
    # No application commands alone does not imply no network activity.
    # Server discovery and session creation can issue a handshake.
    plans = []
    for plan in contract.compile_plans("driver-settings"):
        if (plan.profile == "standalone" and all(
                "settingsSlot" in step.request and step.command is None
                and step.expect.fields["events"] == [] for step in plan.steps)):
            plans.append(plan)
    plans.extend(contract.compile_plans("cursor-replies"))
    plans.extend(p for p in contract.compile_plans("runner-programs") if p == runner_cases.idle_pool())
    plans.extend(p for p in contract.compile_plans(contract.pool_settings.SUITE)
                 if p == contract.pool_settings.metadata(borrow=False))
    local = (*bulk_handles.local(), *collection_bulk.local())
    plans.extend(plan for plan in contract.compile_plans("bulk-api") if plan in local)
    return plans


def exercise_local(binary, plan):
    if plan.name == contract.driver_runtime.NAME:
        values = driver.invoke_runtime(binary, plan)
    elif plan in contract.local_cases()[contract.library.SUITE]:
        values = driver.invoke_library(binary, plan)
    elif plan in contract.local_cases()[contract.bson_time.SUITE]:
        values = driver.invoke_bson_time(binary, plan)
    elif plan in contract.local_cases()[contract.vector_views.SUITE]:
        values = driver.invoke_bson_vectors(binary, plan)
    elif plan in contract.local_cases()[contract.bson_prose.SUITE]:
        values = driver.invoke_bson_prose(binary, plan)
    elif plan in contract.local_cases()[contract.bson_corpus.SUITE]:
        values = driver.invoke_bson_corpus(binary, plan)
    elif type(plan) is contract.log_settings.Program:
        values = driver.invoke_log_settings(binary, plan)
    elif plan in contract.local_cases()[contract.socket_calls.SUITE]:
        values = driver.invoke_sockets(binary, plan)
    elif plan in contract.local_cases()[contract.tls_streams.SUITE]:
        values = driver.invoke_tls(binary, plan)
    elif plan in driver.dns_programs():
        values = driver.invoke_dns(binary, plan)
    elif plan in contract.local_cases()[contract.dns_srv.SUITE]:
        values = driver.invoke_dns_srv(binary, plan)
    elif plan in contract.local_cases()[contract.dns_txt.SUITE]:
        values = driver.invoke_dns_txt(binary, plan)
    elif plan in contract.local_cases()[contract.uri_disclosure.SUITE]:
        values = driver.invoke_uri_disclosure(binary, plan)
    elif plan in contract.local_cases()[contract.uri_prose.SUITE]:
        values = driver.invoke_uri_prose(binary, plan)
    elif plan.profile == contract.uri_parser.PROFILE:
        values = driver.invoke_parser(binary, plan)
    elif plan not in local_plans():
        raise ValueError("expected a registered local driver plan")
    else:
        values = driver.invoke_local(binary, plan)
    check_calls(plan, values)


def select_suites(suite, name=None, additional=()):
    """Compile every selected program before the adapter or its peer starts."""
    known = ("local", *contract.LOCAL_SUITES, *contract.DRIVER_SUITES)
    if additional and (name is not None or suite == "all"):
        raise ValueError("--also-suite requires complete named driver suites")
    keys = known if suite == "all" else (suite, *additional)
    if len(set(keys)) != len(keys) or set(keys) - set(known):
        raise ValueError("duplicate or unknown driver suite")
    groups = {}
    for key in keys:
        if key == "local":
            cases = [(None, p, ()) for p in local_plans() if not name or p.name == name]
        elif key in contract.LOCAL_SUITES:
            cases = [(None, p, ()) for p in contract.local_cases()[key] if not name or p.name == name]
        else:
            model, _ = contract.DRIVER_SUITES[key]
            cases = [(c, *c.compile()) for c in model.CASES if not name or c.name == name]
        if cases:
            groups[key] = cases
        elif not name:
            raise ValueError(f"empty driver-model suite {key}")
    if not groups:
        raise ValueError("unknown driver-model case")
    driver_tail.conditions()
    return groups


def evaluate(binary, compiled, report):
    for case, plan, replies in compiled:
        rules = sorted({r for step in plan.steps for r in step.rules})
        try:
            if case is None:
                exercise_local(binary, plan)
                result = {"calls": len(plan.steps)}
            else:
                result = exercise(binary, case, plan, replies)
            report["cases"][plan.name] = {**result, "rules": rules, "checkedCalls": len(plan.steps)}
            print(plan.name, "passed,", ", ".join(f"{k}={v}" for k, v in result.items()))
        except (Violation, OSError, ValueError) as error:
            failure = {"case": plan.name, "rules": rules, "reason": str(error)[:256]}
            if type(error) is CallMismatch:
                failure["callMismatch"] = error.position
                if error.tail is not None:
                    failure["postFailure"] = error.tail
            if type(error) is PeerMismatch:
                failure["peerMismatch"] = error.position
                if error.calls is not None:
                    failure["peerCalls"] = error.calls
            report["failures"].append(failure)
            print(f"{plan.name} failed, {str(error)[:256]}")


def prepare(suite, additional):
    # "local" includes a subset of live programs. Every dedicated private
    # selection comes exclusively from driver_cases and local_inventory.
    if suite in ("all", "local") or "local" in additional:
        contract.compile_plans("all")
        return "full"
    sources.verify_inventory()
    contract.isolated()
    rules = contract.rulebook()
    contract.driver_cases(rules)
    contract.local_inventory(rules)
    return "private"


def run(args):
    prepared = datetime.now(timezone.utc).isoformat()
    start = time.monotonic()
    version, harness = contract.contract_id(), contract.harness_id()
    additional = getattr(args, "also_suite", ())
    scope = prepare(args.suite, additional)
    groups = select_suites(args.suite, args.case, additional)
    hashes = contract_export.verify([case for cases in groups.values() for case in cases])
    registry = contract.rulebook()
    reports = []
    with tempfile.TemporaryDirectory() as directory:
        dns = {p.name for p in driver.dns_programs()}
        with_dns = any(p.name in dns for cases in groups.values() for _, p, _ in cases)
        binary = driver.compile_adapter(directory, args.offline, dns=with_dns)
        identity = targets.binary_id(binary)
        dns_identity = targets.binary_id(binary.with_name("driver-dns")) if with_dns else None
        preparation = time.monotonic() - start
        for key, compiled in groups.items():
            began = time.monotonic()
            plans = [plan for _, plan, _ in compiled]
            reviews = contract.mandatory_reviews(plans, registry)
            report = {"target": "driver-model", "suite": key, "specSHA256": version,
                      "harnessSHA256": harness, "timeUTC": datetime.now(timezone.utc).isoformat(),
                      "historySHA256": {p.name: hashes[p.name] for p in plans},
                      "mandatoryReviews": reviews, "cases": {}, "failures": [], "driverSHA256": identity}
            if any(p.name in dns for p in plans):
                report["dnsAdapterSHA256"] = dns_identity
            evaluate(binary, compiled, report)
            report["secondsIncludingStartup"] = round(preparation + time.monotonic() - began, 3)
            report["sharedPreparationSeconds"] = round(preparation, 3)
            report["preparationScope"] = scope
            report["sharedPreparationUTC"] = prepared
            report["verdict"] = "failed" if report["failures"] else "source-review" if reviews else "passed"
            reports.append(report)
        if identity != targets.binary_id(binary):
            raise RuntimeError("C adapter changed during the driver-model run")
        if with_dns and dns_identity != targets.binary_id(binary.with_name("driver-dns")):
            raise RuntimeError("DNS observer changed during the driver-model run")
    if (version, harness) != (contract.contract_id(), contract.harness_id()):
        raise RuntimeError("specification or harness changed during the driver-model run")
    for report in reports:
        key = report["suite"]
        print(f"driver-model {key} {len(report['cases'])}/{len(groups[key])} cases, {report['verdict']}")
        for rule in sorted(report["mandatoryReviews"]):
            print(f"Mandatory driver rule {rule} remains under source review.")
        deployments.record(report)
    print(f"Evaluated {len(hashes)} driver programs in {time.monotonic() - start:.3f} s "
          f"with one preparation of {preparation:.3f} s")
    if any(r["failures"] for r in reports):
        raise SystemExit(1)
    if any(r["mandatoryReviews"] for r in reports):
        raise SystemExit(3)
