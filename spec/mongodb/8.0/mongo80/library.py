"""Library-level C APIs checked in a fresh process and temporary directory."""

from .client import ClientHistory
from .driver_runtime import LIFE, call
from .terms import Kind, Long, TextIncludes


SUITE = "library"
HANDSHAKE = "client.library_handshake"
LOG = "client.library_log"
ROUTE = "client.library_default_log"
RANDOM = "client.library_random"
FILE = "client.library_file"
SCAN = "client.library_scan"
DEFAULT_SCAN = "client.library_scan_default"
LEVELS = ("ERROR", "CRITICAL", "WARNING", "MESSAGE", "INFO", "DEBUG", "TRACE")
DOMAIN = "contract"
MESSAGE = "value=17"
PAYLOAD = "abc123"


def program(name, *steps):
    calls = (call("init", LIFE), *steps, call("cleanup", LIFE))
    return ClientHistory("driver-library-" + name, calls, profile="driver-local")


def logging():
    yield call("log_set_handler", LOG, capture=True)
    for level, name in enumerate(LEVELS):
        yield call("log_level_str", LOG, name, level=level)
        # Both pinned driver builds have tracing disabled at compile time.
        record = {"level": level, "domain": DOMAIN, "message": MESSAGE, "sameContext": True}
        yield call("log", LOG, [record] if name != "TRACE" else [], level=level, domain=DOMAIN, number=17)
    for toggle in ("disable", "enable"):
        yield call("log_trace_" + toggle, LOG)
        yield call("log", LOG, [], level=6, domain=DOMAIN, number=17)
    yield call("log_set_handler", LOG, capture=False)
    yield call("log", LOG, [], level=2, domain=DOMAIN, number=17)


def routes():
    for level, name in enumerate(LEVELS):
        line = TextIncludes((name + ":", DOMAIN + ": " + MESSAGE + "\n"))
        observed = {"out": "", "err": ""}
        observed["err" if level < 3 else "out"] = line
        yield call("log_default_handler", ROUTE, observed, level=level, domain=DOMAIN, message=MESSAGE)


def stream():
    yield call("stream_file_new_for_path", FILE, {"missing": True}, mode="read")
    yield call("stream_file_new_for_path", FILE, {"created": True}, mode="create")
    yield call("stream_write", FILE, Long(len(PAYLOAD)), data=PAYLOAD)
    yield call("stream_flush", FILE, 0)
    yield call("stream_close", FILE, 0)
    yield call("stream_destroy", FILE)
    yield call("stream_file_new_for_path", FILE, {"exists": True}, mode="create")
    yield call("stream_file_new_for_path", FILE, {"created": True}, mode="read")
    yield call("stream_read", FILE, {"count": Long(len(PAYLOAD)), "data": PAYLOAD}, size=len(PAYLOAD))
    yield call("stream_close", FILE, 0)
    yield call("stream_destroy", FILE)


def scan(once):
    # The stream initiator always fails locally. No socket is opened.
    # Returning NULL from the factory fails setup before a stream starts.
    # The failure path does not mark the stream's five-second cooldown.
    value = {"selected": False, "selectionError": True, "sameContext": True, "sameHost": True,
             "attempts": 2 if once is False else 1, "waits": 1 if once is False else 0,
             "sleep": Kind.POSITIVE_INT64 if once is False else Long(0)}
    rule = DEFAULT_SCAN if once is None else SCAN
    options = {} if once is None else {"tryOnce": once}
    yield call("client_new", rule, True, timeoutMS=900, **options)
    yield call("client_set_stream_initiator", rule)
    yield call("client_set_usleep_impl", rule)
    yield call("client_select_server", rule, value)
    yield call("client_destroy", rule)


def histories():
    from . import discovery_defaults, encryption_options
    return [program("handshake", call("handshake_data_append", HANDSHAKE, True,
                                     driverName="contract", driverVersion="1.0.0", platform="adapter")),
            program("log", *logging()), program("default-log", *routes()),
            program("entropy", call("rand_seed", RANDOM, size=32), call("rand_status", RANDOM, 1),
                    call("rand_add", RANDOM, size=32, entropy=0.0), call("rand_status", RANDOM, 1)),
            program("path", *stream()), program("once", *scan(True)), program("wait", *scan(False)),
            program("default-scan", *scan(None)),
            *discovery_defaults.histories(),
            *encryption_options.histories()]
