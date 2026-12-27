"""Private POSIX socket and stream programs. No URI or database is used."""

from .client import Call, ClientHistory
from .terms import Binary, Contains, ElapsedMillis, Kind, require


SUITE = "socket-calls"
PROFILE = "driver-local"
LISTENER, CLIENT, SERVER = "listener", "client", "server"
PAYLOAD = b"\x00a\xffb\x00"


def call(role, api, rule, value, *, received=None, **inputs):
    observed = {"value": value, "events": []}
    if received is not None:
        observed["data"] = Binary(received)
    return Call(("client.socket_" + rule,), None, {"api": "mongoc_" + api, "role": role, **inputs},
                Contains(observed, ("error",) if received is not None else ("error", "data")))


def start():
    return (
        call(LISTENER, "socket_new", "listen", True),
        call(LISTENER, "socket_setsockopt", "listen", 0),
        call(LISTENER, "socket_bind", "listen", 0),
        call(LISTENER, "socket_getsockname", "listen", True),
        call(LISTENER, "socket_inet_ntop", "address", "ipv4 127.0.0.1"),
        call(LISTENER, "socket_listen", "listen", 0),
        call(LISTENER, "socket_accept", "pair", False, waitMS=0),
        call(CLIENT, "socket_new", "listen", True),
        call(CLIENT, "socket_connect", "pair", 0),
        call(LISTENER, "socket_accept", "pair", True, waitMS=2000),
        call(LISTENER, "socket_destroy", "close", True),
        call(SERVER, "socket_getnameinfo", "address", Kind.NONEMPTY),
        call(CLIENT, "socket_getnameinfo", "address", Kind.NONEMPTY),
    )


def finish(role, stream=False):
    prefix, rule = ("stream", "stream") if stream else ("socket", "close")
    return (call(role, prefix + "_close", rule, 0),
            call(role, prefix + "_destroy", rule, True))


def readable(role, ready=True):
    return call(role, "socket_poll", "poll", int(ready), waitMS=2000 if ready else 0)


def transfer(sender, vector):
    require(sender in (CLIENT, SERVER) and type(vector) is bool, "one direction of a private socket pair")
    receiver = SERVER if sender == CLIENT else CLIENT
    api = "socket_sendv" if vector else "socket_send"
    sent = call(sender, api, "bytes", len(PAYLOAD), payload=Binary(PAYLOAD), split=2 if vector else 0)
    # POSIX may split a write anywhere. A one-byte buffer makes each
    # successful observation independent of TCP segment boundaries.
    return ClientHistory(f"{api}_{sender}", (
        *start(), readable(receiver, False), sent, readable(receiver),
        call(receiver, "socket_check_closed", "poll", False),
        call(sender, "socket_close", "close", 0), *finish(sender),
        call(receiver, "socket_check_closed", "poll", False),
        *(call(receiver, "socket_recv", "bytes", 1, waitMS=2000, received=bytes([b])) for b in PAYLOAD),
        readable(receiver), call(receiver, "socket_check_closed", "close", True),
        call(receiver, "socket_recv", "close", 0, waitMS=2000, received=b""), *finish(receiver),
    ), profile=PROFILE)


def retry(wait):
    require(type(wait) is int and wait in (0, 25), "nonblocking or expired receive")
    return ClientHistory(f"socket_retry_{wait}", (
        *start(), call(SERVER, "socket_recv", "timeout", -1, waitMS=wait),
        call(SERVER, "socket_errno", "timeout", "ETIMEDOUT" if wait else "EAGAIN"),
        call(CLIENT, "socket_send", "bytes", 1, payload=Binary(b"!"), split=0),
        call(SERVER, "socket_recv", "bytes", 1, waitMS=2000, received=b"!"),
        call(SERVER, "socket_errno", "timeout", "none"),
        *finish(SERVER), *finish(CLIENT),
    ), profile=PROFILE)


def wrap(role):
    return (call(role, "stream_socket_new", "stream", True),
            call(role, "stream_socket_get_socket", "stream", True),
            call(role, "stream_setsockopt", "stream", 0))


def stream(wait):
    require(type(wait) is int and wait in (0, 25), "bounded stream receive")
    return ClientHistory(f"socket_stream_{wait}", (
        *start(), *wrap(CLIENT), *wrap(SERVER),
        call(SERVER, "stream_readv", "stream_io", -1, waitMS=wait, size=5, split=1),
        call(SERVER, "stream_timed_out", "stream_io", wait > 0),
        call(SERVER, "stream_should_retry", "stream_io", wait == 0),
        call(CLIENT, "stream_writev", "stream_io", len(PAYLOAD), payload=Binary(PAYLOAD), split=2),
        call(SERVER, "stream_readv", "stream_io", len(PAYLOAD), waitMS=2000, size=len(PAYLOAD),
             split=3, received=PAYLOAD),
        call(SERVER, "stream_timed_out", "stream_io", False),
        call(SERVER, "stream_should_retry", "stream_io", False),
        call(SERVER, "stream_check_closed", "stream_io", False),
        *finish(CLIENT, True),
        # Use the borrowed socket only for readiness before checking EOF.
        readable(SERVER), call(SERVER, "stream_check_closed", "stream_io", True), *finish(SERVER, True),
    ), profile=PROFILE)


def deadline(unit):
    """No sender can satisfy this accept. Only expiry can complete the call."""
    require(unit in ("us", "ms"), "two pinned socket deadline readings")
    wait = 120
    request = {"api": "mongoc_socket_accept", "role": LISTENER, "waitMS": wait, "deadlineUnit": unit}
    # Integer conversions into the selected unit and poll can each
    # discard a sub-millisecond part.
    result = Contains({"events": [], "value": False, "guardExpired": False,
                       "elapsedMS": ElapsedMillis(wait - 2)}, ("error", "data"))
    attempt = Call(("client.socket_accept_" + unit,), None, request, result)
    return ClientHistory("socket_deadline_" + unit, (*start()[:6], attempt,
                         call(LISTENER, "socket_destroy", "close", True)), profile=PROFILE)


def histories():
    return (*(transfer(sender, vector) for sender in (CLIENT, SERVER) for vector in (False, True)),
            retry(0), retry(25), stream(0), stream(25), deadline("us"), deadline("ms"))
