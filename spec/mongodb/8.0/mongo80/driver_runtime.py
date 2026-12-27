"""One local process, the installed C driver release and its supported minimum versions."""

from .client import Call, ClientHistory
from .terms import Contains, require


SUITE = "driver-runtime"
NAME = "driver-runtime-release"
LIFE, VERSION, MINIMUM = ("client.runtime_" + k for k in ("life", "version", "minimum"))


def release(version):
    parts = version.split(".")
    require(len(parts) == 3 and all(v.isascii() and v.isdecimal() and len(v) <= 10
                                    and int(v) < 2**31 - 1 and str(int(v)) == v
                                    for v in parts), "three decimal release numbers")
    return tuple(map(int, parts))


def call(api, rule, value=None, **fields):
    expected = {"events": [], "returned": True}
    absent = ("error", "value") if value is None else ("error",)
    if value is not None:
        expected["value"] = value
    return Call((rule,), None, {"api": "mongoc_" + api, **fields}, Contains(expected, absent))


def program(version):
    current = release(version)
    major, minor, micro = current
    calls = [call("init", LIFE), call("get_version", VERSION, version)]
    for label, component in zip(("major", "minor", "micro"), current):
        calls.append(call("get_" + label + "_version", VERSION, component))
    for minimum in (current, (major, minor, micro - 1), (major, minor, micro + 1),
                    (major, minor - 1, micro + 1), (major, minor + 1, micro),
                    (major - 1, minor + 1, micro + 1), (major + 1, 0, 0)):
        if min(minimum) < 0:
            continue
        a, b, c = minimum
        calls.append(call("check_version", MINIMUM, current >= minimum, major=a, minor=b, micro=c))
    calls.append(call("cleanup", LIFE))
    return ClientHistory(NAME, tuple(calls), profile="driver-local")
