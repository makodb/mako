"""Local libbson helpers for the two time representations used by calendar expressions."""

from .client import Call, ClientHistory
from .objectid_seconds import RELEASE
from .terms import Contains, GeneratedIds, Long, Millis, ObjectId, require


SUITE = "bson-time"
PROFILE = "driver-local"


def call(api, rule, value, **options):
    return Call((rule,), None, {"api": "bson_" + api, **options},
                Contains({"events": [], "returned": True, "value": value}, ("error",)))


def generated():
    """Only owned contexts are destroyed. Keep the PID-caching interpretations separate."""
    own = "client.oid_context"
    yield ClientHistory("bson-objectid-cycle", (
        call("oid_init", "client.oid_cycle", GeneratedIds("cycle"), sample="cycle"),), profile=PROFILE)
    for mode in ("implicit", "default", "checked", "cached", "cached_261"):
        steps = []
        if mode == "default":
            steps.append(call("context_get_default", own, True))
        owned = mode not in ("implicit", "default")
        if owned:
            flag = "BSON_CONTEXT_DISABLE_PID_CACHE" if mode == "checked" else "BSON_CONTEXT_NONE"
            steps.append(call("context_new", own, True, flag=flag))
        release = mode == "cached_261"
        rule = "client.oid_cached_261" if release else "client.oid_fork"
        steps.append(call("oid_init", rule, GeneratedIds("cached" if release else "fork"), sample="fork"))
        if owned:
            steps.append(call("context_destroy", own, True))
        yield ClientHistory("bson-objectid-" + mode, tuple(steps), profile=PROFILE)


def histories(examples):
    """Check four pinned libbson examples and the separate release deserialization value."""
    programs = []
    require(len(examples) == 4, "all pinned ObjectId time cases")
    release = {"objectId": RELEASE.hex(), "milliseconds": 0xdeadbeef * 1000}
    for row in (*examples, release):
        text = row["objectId"]
        oid = ObjectId(bytes.fromhex(text))
        seconds = int.from_bytes(oid.data[:4], "big", signed=False)
        require(len(oid.data) == 12 and seconds * 1000 == row["milliseconds"], "public unsigned ObjectId example")
        calls = (call("oid_is_valid", "client.oid_text", True, text=text, length=24),
                 call("oid_init_from_string", "client.oid_parse", oid, text=text),
                 call("oid_to_string", "client.oid_parse", text.lower()),
                 call("oid_get_time_t", "client.oid_time", Long(seconds)))
        programs.append(ClientHistory(f"bson-objectid-{seconds:08x}", calls, profile=PROFILE))
    sample = "aB123456" * 3
    checks = [(sample, 24, True), (sample, 25, True), (sample, 23, False), (sample[:-1], 23, False),
              (sample + "0", 25, False), ("z" + sample[1:], 24, False), ("", 0, False)]
    programs.append(ClientHistory("bson-objectid-length", tuple(
        call("oid_is_valid", "client.oid_text", valid, text=text, length=length)
        for text, length, valid in checks), profile=PROFILE))
    programs.extend(generated())
    cases = (-(2**63), -86400123, -1001, -1000, -999, -500, -1, 0, 1, 999, 1000,
             (2**31 - 1) * 1000, 2**31 * 1000, (2**32 - 1) * 1000, 2**63 - 1)
    calls = []
    for ms in cases:
        calls.append(call("append_date_time", "client.bson_date", {"date": Millis(ms)}, milliseconds=Long(ms)))
        calls.append(call("iter_date_time", "client.bson_date", Long(ms)))
    programs.append(ClientHistory("bson-signed-milliseconds", tuple(calls), profile=PROFILE))
    return programs
