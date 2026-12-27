"""Private OpenSSL streams. Only the local socket fixture selects a destination."""

from . import socket_calls as tcp
from .client import Call, ClientHistory
from .socket_calls import CLIENT, SERVER
from .terms import Binary, Contains, Kind, require


SUITE = "tls-streams"
PROFILES = ("dns", "ip", "buffered", "resume", "wrong_dns", "wrong_ip", "untrusted", "stall")
REJECT = ("wrong_dns", "wrong_ip", "untrusted")
HANDSHAKE = "stream_tls_handshake_block"


def call(role, api, rule="wrap", value=True, *, error=False, data=None, progress=False, sni=None, **inputs):
    fields = {"value": value, "events": []}
    rules = ("client.tls_" + rule,)
    if sni is not None:
        fields.update(sniHost=sni, sniCount=1)
        rules += ("client.tls_sni",)
    if error:
        fields["error"] = Contains({"streamSocket": True, "message": Kind.NONEMPTY})
    if progress:
        fields["wantsIO"] = True
    if data is not None:
        fields["data"] = Binary(data)
    absent = tuple(k for k in ("error", "data", "wantsIO") if k not in fields)
    return Call(rules, None, {"api": "mongoc_" + api, "role": role, **inputs},
                Contains(fields, absent))


def layers(role):
    return (call(role, "stream_get_tls_stream"), call(role, "stream_get_base_stream"))


def handshake(profile):
    if profile == "stall":
        yield call(CLIENT, HANDSHAKE, "progress", False, waitMS=25, error=True)
        return
    if profile == "resume":
        yield call(CLIENT, "stream_tls_handshake", "progress", False, waitMS=0, progress=True)
    reject = profile in REJECT
    host = "127.0.0.1" if profile == "ip" else "localhost"
    for role in (SERVER, CLIENT):
        yield call(role, HANDSHAKE, "reject" if reject else "verified", not reject, waitMS=3000,
                   error=reject, sni=host if role == SERVER and not reject else None)
    if reject:
        return
    if profile == "buffered":
        for role in (SERVER, CLIENT):
            yield call(role, "stream_buffered_new")
            yield from layers(role)
    for sender, receiver, payload in ((CLIENT, SERVER, tcp.PAYLOAD), (SERVER, CLIENT, tcp.PAYLOAD[::-1])):
        yield call(sender, "stream_writev", "bytes", len(payload), payload=Binary(payload), split=2)
        yield call(receiver, "stream_readv", "bytes", len(payload), data=payload,
                   waitMS=2000, size=len(payload), split=3)


def program(profile):
    require(profile in PROFILES, "a private TLS stream profile")
    name = profile if profile in ("wrong_dns", "wrong_ip", "ip") else "dns"
    return ClientHistory("tls_stream_" + profile, (
        *tcp.start(), *tcp.wrap(CLIENT), *tcp.wrap(SERVER),
        call(SERVER, "ssl_opt_get_default"), call(CLIENT, "ssl_opt_get_default"),
        call(SERVER, "stream_tls_new_with_hostname"), *layers(SERVER),
        call(CLIENT, "stream_tls_new_with_hostname", name=name, untrusted=profile == "untrusted"),
        *layers(CLIENT), *handshake(profile),
        call(CLIENT, "stream_close", value=0), call(CLIENT, "stream_destroy"),
        call(SERVER, "stream_close", value=0), call(SERVER, "stream_destroy"),
    ), profile=tcp.PROFILE)


def histories():
    return tuple(program(p) for p in PROFILES)
