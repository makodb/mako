"""OP_MSG adapter for one target. Observations live only for the current step."""

import socket
import struct
import time

from bsoncodec import cstring, decode, encode, i32, prepare_request
from message_codec import MAX_FRAME, OP_COMPRESSED, OP_MSG, unwrap, wrap
from mongo80 import retention
from mongo80.terms import Violation, check, resolve
from mongo80.wire_compression import Packet


def crc32c(data):
    value = 0xffff_ffff
    for byte in data:
        value ^= byte
        for _ in range(8):
            value = (value >> 1) ^ (0x82f63b78 if value & 1 else 0)
    return value ^ 0xffff_ffff


def frame(request_id, request, sequence=None, flags=0):
    body = dict(request)
    tail = b""
    names = (sequence,) if type(sequence) is str else sequence or ()
    for name in names:
        documents = body.pop(name)
        payload = cstring(name) + b"".join(encode(d) for d in documents)
        tail += b"\x01" + i32(len(payload) + 4) + payload
    payload = b"\x00" + encode(body) + tail
    length = 20 + len(payload) + (4 if flags & 1 else 0)
    msg = struct.pack("<iiiiI", length, request_id, 0, OP_MSG, flags) + payload
    if flags & 1:
        msg += struct.pack("<I", crc32c(msg))
    return msg


def reply(msg, request_id, negotiated=()):
    if not 26 <= len(msg) <= MAX_FRAME:
        raise Violation("wire.frame invalid frame size")
    if struct.unpack_from("<i", msg, 12)[0] == OP_COMPRESSED:
        msg = unwrap(msg, negotiated)
    length, _, response_to, opcode, flags = struct.unpack_from("<iiiiI", msg)
    if length != len(msg) or response_to != request_id or opcode != OP_MSG:
        raise Violation(f"wire.frame invalid header {length=}, {response_to=}, {opcode=}")
    if flags & 0xfffe or flags & (1 << 16):
        raise Violation(f"wire.frame invalid reply flags {flags:#x}")
    if flags & 1:
        if crc32c(msg[:-4]) != struct.unpack("<I", msg[-4:])[0]:
            raise Violation("wire.checksum mismatch")
        msg = msg[:-4]
    # None of the modeled replies has a document sequence.
    if msg[20] != 0:
        raise Violation("wire.body expected a single kind-0 command reply")
    return decode(msg[21:])


def read_exact(connection, n):
    out = bytearray()
    while len(out) < n:
        chunk = connection.recv(n - len(out))
        if not chunk:
            raise Violation(f"wire.frame EOF after {len(out)} of {n} bytes")
        out.extend(chunk)
    return bytes(out)


def dispatch(connection, number, step, env):
    request = prepare_request(resolve(step.request, env))
    msg = frame(number, request, step.sequence, step.flags)
    if type(step) is Packet and step.compressor:
        msg = wrap(msg, step.compressor)
    connection.sendall(msg)


def receive(connection, number, negotiated=()):
    prefix = read_exact(connection, 4)
    length, = struct.unpack("<i", prefix)
    if not 26 <= length <= MAX_FRAME:
        raise Violation(f"wire.frame invalid declared length {length}")
    return reply(prefix + read_exact(connection, length - 4), number, negotiated)


def completion(connection, number, step):
    if type(step) is Packet:
        return receive(connection, number, step.negotiated)
    # The documented minimum for automatic resharding exceeds ordinary
    # socket budgets. An expired transport deadline is always a failure.
    if step.command not in ("reshardCollection", "unshardCollection", "commitReshardCollection",
                             "abortReshardCollection", "moveCollection", "abortUnshardCollection"):
        return receive(connection, number)
    previous = connection.gettimeout()
    try:
        connection.settimeout(600)
        return receive(connection, number)
    finally:
        connection.settimeout(previous)


def observe(connection, number, step, env):
    dispatch(connection, number, step, env)
    return None if step.expect is None else completion(connection, number, step)


def exchange(connection, number, step, env, *, workload=None):
    expiry = bool({"expiry.await", "sampler.purge", *retention.WAITS}.intersection(step.rules))
    if workload is not None:
        expected = "find" if "sampler.read" in step.rules else "update" if "sampler.write" in step.rules else None
        if workload.command != expected or workload.pending or not workload.expect or not step.pending:
            raise ValueError("expected the checked sampler workload immediately before the wait")
    deadline = time.monotonic() + (120 if expiry else 30) if step.pending else None
    while True:
        value = observe(connection, number, step, env)
        if step.expect is None:
            return None
        try:
            check(step.expect, value, env)
            break
        except Violation as error:
            if not step.pending:
                if value.get("ok") == 0 and "code" in value:
                    raise Violation(f"{error} (command error {value['code']!r})") from error
                raise
            try:
                check(step.pending, value, dict(env))
            except Violation:
                raise error from None
            if time.monotonic() >= deadline:
                if retention.WAITS.intersection(step.rules):
                    raise TimeoutError("no completed TTL removal within the observation window")
                if "sampler.purge" in step.rules:
                    raise TimeoutError("no completed sample purge within the test window")
                if workload is not None or "sampler.ready" in step.rules:
                    raise TimeoutError("no active analyzer or stored sample within the 30 second workload window")
                if expiry:
                    raise TimeoutError("no completed pre-image purge within the test window")
                if "session.sync" in step.rules:
                    raise TimeoutError("no synchronized session within the 30 second test window")
                if "voter.visible" in step.rules:
                    raise TimeoutError("no follower convergence within the 30 second test window")
                if "quorum.observe" in step.rules:
                    raise TimeoutError("no active group in the index catalog within 30 seconds")
                if "reshape.observe" in step.rules:
                    raise TimeoutError("no private resharding operation visible within 30 seconds")
                if "reshape.local" in step.rules:
                    raise TimeoutError("no private unshard request visible within 30 seconds")
                if step.command == "getMore":
                    raise TimeoutError("no matching change event within 30 seconds")
                if step.command == "currentOp":
                    raise TimeoutError("no active insert in the private namespace within 30 seconds")
                raise TimeoutError("no writable primary within 30 seconds")
            time.sleep(0.5 if expiry else 0.2 if workload is not None else 0.05)
            if workload is not None:
                check(workload.expect, observe(connection, number - 1, workload, env), env, "sampler workload")
    if step.review:
        try:
            check(step.review.expect, value, {})
        except Violation:
            return False
        return True
    return None


def connect(port):
    return socket.create_connection(("127.0.0.1", port), timeout=10)
