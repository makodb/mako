"""OP_MSG and initial OP_QUERY handshakes for one target."""

import select
import socket
import struct
import time

from bsoncodec import cstring, decode, encode, i32, prepare_request
from message_codec import MAX_FRAME, OP_COMPRESSED, OP_MSG, unwrap, wrap
from mongo80 import boundaries, cursor_outage, dedicated_auto, exhaust, index_outage, jumbo, partition_drain, partition_pause, retention
from mongo80 import default_admission, default_propagation, voters
from mongo80.internal_info import Identify
from mongo80.legacy_hello import Greeting
from mongo80.terms import Violation, check, resolve
from mongo80.wire_compression import Packet, Stream


def crc32c(data):
    value = 0xffff_ffff
    for byte in data:
        value ^= byte
        for _ in range(8):
            value = (value >> 1) ^ (0x82f63b78 if value & 1 else 0)
    return value ^ 0xffff_ffff


def frame(request_id, request, sequence=None, flags=0, *, copies=0):
    body = dict(request)
    tail = b""
    names = (sequence,) if type(sequence) is str else sequence or ()
    for name in names:
        documents = body.pop(name)
        payload = cstring(name) + b"".join(encode(d) for d in documents)
        if copies:
            if name != "documents" or len(documents) != 3 or not 0 < copies <= boundaries.BATCH:
                raise Violation("invalid repeated sequence")
            payload += encode(documents[-1]) * copies
        tail += b"\x01" + i32(len(payload) + 4) + payload
    payload = b"\x00" + encode(body) + tail
    length = 20 + len(payload) + (4 if flags & 1 else 0)
    msg = struct.pack("<iiiiI", length, request_id, 0, OP_MSG, flags) + payload
    if flags & 1:
        msg += struct.pack("<I", crc32c(msg))
    return msg


def answer(request, sequence, document, *, greeting=False, more=False):
    """A scripted server's reply to a legacy greeting or a modern message."""
    ident, = struct.unpack_from("<i", request, 4)
    if greeting:
        opcode, body = 1, struct.pack("<iqii", 0, 0, 0, 1)
    else:
        opcode, body = 2013, struct.pack("<IB", 2 * int(more), 0)
    payload = body + encode(document)
    return struct.pack("<iiii", 16 + len(payload), sequence, ident, opcode) + payload


def reply(msg, request_id, negotiated=()):
    return message(msg, request_id, negotiated, allow_more=False)[0]


def message(msg, request_id, negotiated, *, allow_more, shard_map=False, tls=False, corpus=False):
    if not 26 <= len(msg) <= MAX_FRAME:
        raise Violation("wire.frame invalid frame size")
    if struct.unpack_from("<i", msg, 12)[0] == OP_COMPRESSED:
        msg = unwrap(msg, negotiated)
    length, ident, response_to, opcode, flags = struct.unpack_from("<iiiiI", msg)
    if length != len(msg) or response_to != request_id or opcode != OP_MSG:
        raise Violation(f"wire.frame invalid header {length=}, {response_to=}, {opcode=}")
    if flags & 0xfffc or flags & exhaust.ALLOWED or (flags & 2 and not allow_more):
        raise Violation(f"wire.frame invalid reply flags {flags:#x}")
    if flags & 1:
        if tls:
            raise Violation("wire.tls_codec unexpected checksum on TLS reply")
        if crc32c(msg[:-4]) != struct.unpack("<I", msg[-4:])[0]:
            raise Violation("wire.checksum mismatch")
        msg = msg[:-4]
    # None of the modeled replies has a document sequence.
    if msg[20] != 0:
        raise Violation("wire.body expected a single kind-0 command reply")
    return decode(msg[21:], shard_map=shard_map, corpus=corpus), ident, bool(flags & 2)


def read_exact(connection, n):
    out = bytearray()
    while len(out) < n:
        chunk = connection.recv(n - len(out))
        if not chunk:
            raise Violation(f"wire.frame EOF after {len(out)} of {n} bytes")
        out.extend(chunk)
    return bytes(out)


def query_hello(number, step):
    if (type(step) is not Greeting or step.command not in ("hello", "isMaster", "ismaster")
            or step.limit not in (1, -1) or type(step.secondary_ok) is not bool):
        raise Violation("wire.query_hello only supports a single greeting")
    payload = i32(4 if step.secondary_ok else 0) + cstring("admin.$cmd")
    payload += i32(0) + i32(step.limit) + encode(step.request)
    return struct.pack("<iiii", 16 + len(payload), number, 0, 2004) + payload


def query_reply(data, number):
    if not 41 <= len(data) <= MAX_FRAME:
        raise Violation("wire.query_reply invalid message size")
    length, _, previous, opcode, flags, cursor, first, count = struct.unpack_from("<iiiiIqii", data)
    if length != len(data) or previous != number or opcode != 1 or flags & 3:
        raise Violation("wire.query_reply expected correlated OP_REPLY without failure flags")
    if cursor != 0 or first != 0 or count != 1:
        raise Violation("wire.query_reply expected a single closed response")
    return decode(data[36:])


def dispatch(connection, number, step, env):
    if type(step) is Greeting:
        connection.sendall(query_hello(number, step))
        return
    request = prepare_request(resolve(step.request, env))
    copies = step.count - len(request["documents"]) if type(step) is boundaries.Batch else 0
    msg = frame(number, request, step.sequence, step.flags, copies=copies)
    if isinstance(step, (Packet, Stream)) and step.compressor:
        msg = wrap(msg, step.compressor)
    connection.sendall(msg)


def read_message(connection):
    prefix = read_exact(connection, 4)
    length, = struct.unpack("<i", prefix)
    if not 26 <= length <= MAX_FRAME:
        raise Violation(f"wire.frame invalid declared length {length}")
    return prefix + read_exact(connection, length - 4)


def receive(connection, number, negotiated=()):
    return reply(read_message(connection), number, negotiated)


class ResponseStream:
    """A continued message retains the server's turn on this socket."""

    def __init__(self):
        self.previous = None
        self.seen = set()
        self.sent = 0
        self.pushed = 0
        self.started = None
        self.wait_ms = 0

    def exchange(self, connection, number, step, env):
        if self.previous is None:
            self.seen.clear()
            self.started = time.monotonic()
            self.wait_ms = 0
            dispatch(connection, number, step, env)
            self.sent += 1
            correlation = number
        else:
            correlation = self.previous
            self.pushed += 1
        negotiated = step.negotiated if type(step) is Stream else ()
        data = read_message(connection)
        body, ident, more = message(data, correlation, negotiated,
                                    allow_more=bool(step.flags & exhaust.ALLOWED))
        if (type(step) is Stream and step.compressor == "snappy" and body.get("ok") == 1
                and struct.unpack_from("<i", data, 12)[0] != OP_COMPRESSED):
            raise Violation("wire.stream_codec uncompressed successful Snappy exhaust batch")
        if ident in self.seen:
            raise Violation("wire.exhaust repeated reply identifier")
        if more and (step.terminal or body.get("ok") == 0):
            raise Violation("wire.exhaust continued beyond termination")
        if step.wait_ms:
            # Measure cumulative time from the last explicit request.
            # A queued message can arrive immediately after its predecessor.
            self.wait_ms += step.minimum_wait_ms()
            if (time.monotonic() - self.started) * 1000 < self.wait_ms:
                raise Violation("awaitable hello returned early for an unchanged topology")
        check(step.expect, body, env)
        self.seen.add(ident)
        self.previous = ident if more else None
        if step.close:
            connection.close()
            self.previous = None


def completion(connection, number, step):
    if {"binary.corpus_storage", "binary.column_validation"}.intersection(step.rules):
        return message(read_message(connection), number, (), allow_more=False, corpus=True)[0]
    if step.command == "getShardMap" and {"route.addresses", "dedicated.addresses"}.intersection(step.rules):
        return message(read_message(connection), number, (), allow_more=False, shard_map=True)[0]
    if type(step) is Greeting:
        prefix = read_exact(connection, 4)
        length, = struct.unpack("<i", prefix)
        if not 41 <= length <= MAX_FRAME:
            raise Violation("wire.query_reply invalid declared size")
        return query_reply(prefix + read_exact(connection, length - 4), number)
    if isinstance(step, Packet):
        if "wire.tls_codec" in step.rules:
            return message(read_message(connection), number, step.negotiated, allow_more=False, tls=True)[0]
        return receive(connection, number, step.negotiated)
    # The documented minimum for automatic resharding exceeds ordinary
    # socket budgets. An expired transport deadline is always a failure.
    outage = bool({"outage.required", "outage.partial", "outage.restore",
                   index_outage.REJECT, index_outage.RECOVER, *cursor_outage.WAITS}.intersection(step.rules))
    waiting = outage or dedicated_auto.ORPHANS in step.rules
    if not waiting and step.command not in ("reshardCollection", "unshardCollection", "commitReshardCollection",
                             "abortReshardCollection", "moveCollection", "abortUnshardCollection"):
        return receive(connection, number)
    previous = connection.gettimeout()
    try:
        connection.settimeout(120 if waiting else 600)
        return receive(connection, number)
    finally:
        connection.settimeout(previous)


def observe(connection, number, step, env):
    dispatch(connection, number, step, env)
    return None if step.expect is None else completion(connection, number, step)


class ReplyMismatch(Violation):
    """One complete reply was decoded but failed its command predicate."""

    def __init__(self, reason, comparison=None):
        self.comparison = comparison
        super().__init__(reason)


def comparison(review, value):
    """Keep only a separate verdict, independent of primary predicate bindings."""
    if review is None:
        return None
    try:
        check(review.expect, value, {})
    except Violation:
        return False
    return True


class ChainingMismatch(ReplyMismatch):
    """A complete disabled-request status with mutually consistent source fields."""

    def __init__(self, source):
        if source not in ("requested secondary", "no source"):
            raise ValueError("unrecognized disabled-request source")
        self.source = source
        super().__init__(f"expected primary with chaining disabled, observed {source}")


class SyncSourceTimeout(TimeoutError):
    """The last reply matched a permitted interim status at the deadline."""

    def __init__(self, elapsed, polls, last):
        super().__init__("the requested sync source did not converge within 30 seconds")
        self.window = {"elapsedMS": int(elapsed * 1000), "polls": polls, "last": last}


def exchange(connection, number, step, env, *, workload=None, moving=None, checked=None):
    if type(step) is Identify:
        host, port = connection.getsockname()
        address = f"{host}:{port}"
        if step.local_endpoint.name in env or not step.local_endpoint.kind.accepts(address):
            raise Violation("invalid or duplicate caller endpoint")
        env[step.local_endpoint.name] = address
    if moving is not None and not {"transfer.active", "transfer.online", "transfer.abort"}.intersection(step.rules):
        raise ValueError("unexpected concurrent collection move")
    slow = bool({"expiry.await", "sampler.purge", jumbo.WAIT, dedicated_auto.WAIT, partition_drain.WAIT,
                 partition_pause.ROUND, default_propagation.WAIT, default_admission.WAIT,
                 *retention.WAITS}.intersection(step.rules))
    if workload is not None:
        expected = "find" if "sampler.read" in step.rules else "update" if "sampler.write" in step.rules else None
        if workload.command != expected or workload.pending or not workload.expect or not step.pending:
            raise ValueError("expected the checked sampler workload immediately before the wait")
    started = time.monotonic() if step.pending else None
    previous_counter = None
    polls = 0
    window = 120 if slow else 30
    interval = 0.5 if slow else 0.2 if workload is not None else 0.05
    while True:
        if moving is not None and select.select([moving], [], [], 0)[0]:
            raise Violation("collection move replied or closed before the scheduled operation")
        value = observe(connection, number, step, env)
        if step.expect is None:
            return None
        try:
            check(step.expect, value, env)
            break
        except Violation as error:
            if not step.pending:
                if (step.command == "replSetGetStatus"
                        and {"chain.ignored", "chain.donor_ahead", "chain.donor_current"}.intersection(step.rules)):
                    # Classify only complete, coherent status replies. Never
                    # weaken the manual's required primary or record addresses.
                    requested = "right" if step.via == "left" else "left"
                    for source, label in ((requested, "requested secondary"), (None, "no source")):
                        try:
                            check(voters.source_status(step.via, source), value, dict(env))
                        except Violation:
                            continue
                        raise ChainingMismatch(label) from error
                reason = str(error)
                if value.get("ok") == 0 and "code" in value:
                    reason += f" (command error {value['code']!r})"
                raise ReplyMismatch(reason, comparison(step.review, value)) from error
            try:
                check(step.pending, value, dict(env))
            except Violation:
                raise error from None
            if "force.return" in step.rules:
                # Only fully checked phase replies get here. Repetition is
                # normal but a process cannot go backwards in topologyVersion.
                counter = value["topologyVersion"]["counter"]
                if previous_counter is not None and counter < previous_counter:
                    raise Violation("topologyVersion counter regressed during step-up")
                previous_counter = counter
            if "dedicated.cleanup" in step.rules and value.get("state") == "pendingDataCleanup":
                # See manual/reference/parameters.txt:4557-4568 and
                # core/sharding-balancer-administration.txt:211-231. The
                # populated drain may queue an internal and a user deletion.
                # This budget is measured once from the first request. The
                # minimum per range imposes no upper bound on the server.
                ranges = 2 if dedicated_auto.QUEUED in step.rules else 1
                window, interval = ranges * 900 + 120, 1
            polls += 1
            elapsed = time.monotonic() - started
            if elapsed >= window:
                if "failpoint.commit" in step.rules:
                    raise TimeoutError("committed write invisible before retry for 30 seconds")
                if {"maint.restart", "maint.immediate_stop"}.intersection(step.rules):
                    raise TimeoutError("background compaction transition still busy after 30 seconds")
                if dedicated_auto.WAIT in step.rules:
                    raise TimeoutError("application range still on draining config shard after 120 seconds")
                if partition_drain.WAIT in step.rules:
                    raise TimeoutError("application ranges remain on draining config shard after 120 seconds")
                if partition_pause.ROUND in step.rules:
                    raise TimeoutError("no additional balancer round within 120 seconds")
                if jumbo.WAIT in step.rules:
                    raise TimeoutError("no jumbo label on the populated interval within 120 seconds")
                if retention.WAITS.intersection(step.rules):
                    raise TimeoutError("no completed TTL removal within the observation window")
                if "sampler.purge" in step.rules:
                    raise TimeoutError("no completed sample purge within the test window")
                if workload is not None or {"sampler.ready", "sampler.marker", "sampler.routed_ready",
                                            "sampler.shard_ready"}.intersection(step.rules):
                    raise TimeoutError("no active analyzer or stored sample within the 30 second workload window")
                if {default_propagation.WAIT, default_admission.WAIT}.intersection(step.rules):
                    raise TimeoutError("no matching defaults revision within 120 seconds")
                if slow:
                    raise TimeoutError("no completed pre-image purge within the test window")
                if "session.sync" in step.rules:
                    raise TimeoutError("no synchronized session within the 30 second test window")
                if "voter.visible" in step.rules:
                    raise TimeoutError("no follower convergence within the 30 second test window")
                if "voter.sync_status" in step.rules or "chain.recheck" in step.rules:
                    # The pending predicate above checked the local member row,
                    # top-level fields and role against the original bindings.
                    last = "none" if value["syncSourceId"] == -1 else "other secondary"
                    raise SyncSourceTimeout(elapsed, polls, last)
                if "quorum.observe" in step.rules:
                    raise TimeoutError("no active group in the index catalog within 30 seconds")
                if "chain.source" in step.rules:
                    raise TimeoutError("no convergence on the expected upstream member within 30 seconds")
                if "chain.advertise" in step.rules:
                    raise TimeoutError("member did not advertise the revised config within 30 seconds")
                if {"owners.complete", "owners.after_balance"}.intersection(step.rules):
                    raise TimeoutError("empty shard did not finish draining within 30 seconds")
                if "dedicated.complete" in step.rules:
                    pending = value.get("pendingRangeDeletions")
                    occupied = bool(value.get("firstNonEmptyCollection"))
                    raise TimeoutError(f"config shard did not finish draining within {window} seconds "
                                       f"(state={value['state']}, deletions={pending}, nonempty={occupied})")
                if "transfer.active" in step.rules:
                    raise TimeoutError("no live collection move on the private router within 30 seconds")
                if "drain.finish" in step.rules:
                    raise TimeoutError("empty donor remained registered after the forced migration for 30 seconds")
                if "reshape.observe" in step.rules:
                    raise TimeoutError("no private resharding operation visible within 30 seconds")
                if {dedicated_auto.TASK, "partition.left_task"}.intersection(step.rules):
                    raise TimeoutError("no ready deletion task for the migrated UUID within 30 seconds")
                if "reshape.local" in step.rules:
                    raise TimeoutError("no private unshard request visible within 30 seconds")
                if step.command == "getMore":
                    raise TimeoutError("no matching change event within 30 seconds")
                if step.command == "currentOp":
                    raise TimeoutError("no active insert in the private namespace within 30 seconds")
                if "balance.aborted" in step.rules:
                    raise TimeoutError("disconnected transaction not counted as aborted within 30 seconds")
                if "balance.reap_cursor" in step.rules:
                    raise TimeoutError("disconnected cursor still listed after 30 seconds")
                if {"balance.open_cursor", "balance.begin"}.intersection(step.rules):
                    raise TimeoutError("no matching idle cursor or transaction within 30 seconds")
                raise TimeoutError("no writable primary within 30 seconds")
            time.sleep(interval)
            if workload is not None:
                check(workload.expect, observe(connection, number - 1, workload, env), env, "sampler workload")
    if checked is not None:
        checked(value)
    return comparison(step.review, value)


def connect(port):
    return socket.create_connection(("127.0.0.1", port), timeout=10)
