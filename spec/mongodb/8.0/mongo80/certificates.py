"""A held TLS connection and an independent handshake after a live reload."""

from dataclasses import replace

from . import replica, secure
from .client import ClientHistory
from .locks import admin
from .terms import Contains, FreshPassword, History, Kind, Number, OneOf, Violation, fail, ok, require

COMMAND = "rotateCertificates"
MESSAGE = "private certificate rotation"
CASES = ("replace", "message", "missing", "invalid")
PROBES = ("cert.original", "cert.held", "cert.retain", "cert.fresh")


def status(success):
    other = {} if success else {"errmsg": Kind.NONEMPTY}
    return OneOf(tuple(Contains({"ok": value, **other}, ("writeErrors", "writeConcernError"))
                       for value in (success, Number(int(success)))))


def probe(rule):
    step, = secure.handshake().steps
    return replace(step, rules=(*step.rules, rule))


def schedule(case):
    require(case in CASES, "unknown certificate operation")
    steps = [probe("cert.original")]
    if case in ("missing", "invalid"):
        error = admin("cert." + case, {COMMAND: 1}, status(False))
        steps.extend((replace(error, rules=(*error.rules, "cert.status")),
                      probe("cert.held"), probe("cert.retain")))
    cmd = {COMMAND: 1}
    if case == "message":
        cmd["message"] = MESSAGE
    success = admin("cert.reload", cmd, status(True))
    rules = (*success.rules, "cert.status")
    if case == "message":
        rules += ("cert.message",)
    steps.extend((replace(success, rules=rules), probe("cert.held"), probe("cert.fresh")))
    return History("cert-" + case, tuple(steps), replica.CERTS)


def histories():
    return tuple(schedule(case) for case in CASES)


def new_connection(step):
    return bool({"cert.retain", "cert.fresh"}.intersection(step.rules))


def peer(step, observed, original, replacement):
    if (not original or not replacement or original == replacement
            or sum(rule in step.rules for rule in PROBES) != 1):
        raise Violation("expected distinct issued leaves and a single TLS probe")
    expected = replacement if "cert.fresh" in step.rules else original
    if observed != expected:
        raise Violation("the peer did not present the required certificate")


def logged(step, before, after):
    if (step.request.get("message") != MESSAGE or not after.startswith(before)
            or MESSAGE.encode() not in after[len(before):]):
        raise Violation("certificate rotation message missing from new log entries")


def permissions():
    a = secure.Access()
    a.bootstrap()
    accounts = (("fileOperator", "logRotate"), ("certificateOperator", COMMAND))
    for name, action in accounts:
        grants = [{"resource": {"cluster": True}, "actions": [action]}]
        a.send("client.cert_roles", "admin", {"createRole": name, "roles": [], "privileges": grants}, ok())
        a.send("client.cert_roles", "admin", {"createUser": name, "pwd": FreshPassword(),
               "mechanisms": [secure.SHA256], "roles": [name]}, ok())
    for name, action in accounts:
        a.login("admin", name)
        identity = {"authenticatedUsers": [{"user": name, "db": "admin"}],
                    "authenticatedUserRoles": [{"role": name, "db": "admin"}]}
        a.send("client.secure_identity", "admin", {"connectionStatus": 1}, ok(authInfo=Contains(identity)))
        allowed = action == COMMAND
        a.send("client.cert_access", "admin", {COMMAND: 1}, status(True) if allowed else fail(13),
               allowed=allowed)
    return ClientHistory("driver-certificate_permissions", tuple(a.calls), profile="secure")
