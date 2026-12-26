"""Local protocol projections of the optional human OIDC driver examples."""

from . import fail_points, oidc
from .driver_helpers import Program
from .pool_events import Check

SUITE = "oidc-human"
USER = "test_user1@example.invalid"
SECOND = "test_user2@example.invalid"
CASES = ("1.1", "1.2", "1.3", "1.4", "1.5", "1.6", "1.6b", "1.7", "1.7b", "1.8",
         "2.1", "2.2", "2.3", "3.1", "3.2", "4.1", "4.2", "4.3", "4.4")
FIRST = ("1.1", "1.2", "1.3", "1.4", "1.8", "2.1")
BLOCKED = ("1.6", "1.6b", "1.7", "1.7b")
REAUTH = ("2.3", "4.1", "4.2", "4.3", "4.4")
START = ["principal", "continue", "find"]
READ = ["started", "succeeded"]
FAILED = ["started", "failed"]
SRV = "mongodb+srv://example.com/?authMechanism=MONGODB-OIDC"
HOSTS = "&authMechanismProperties=ALLOWED_HOSTS:%5B%22example.com%22%5D"
CONSTRUCTORS = ("1.7srv", "1.7control")


def history(case):
    if case in CONSTRUCTORS:
        rejected = case == "1.7srv"
        req = {"case": case, "oidcConstructor": True, "uri": SRV + (HOSTS if rejected else "")}
        expected = {"result": "config" if rejected else "created", "callbacks": 0}
        step = Check("find", req, ("client.oidc_srv_uri" if rejected else "client.oidc_srv_control",), expected)
        return Program("human_oidc_" + case.replace(".", "_"), (step,), fail_points.PROFILE, SUITE,
                       len(CASES) + CONSTRUCTORS.index(case))
    req = {"case": case, "appName": oidc.APP, "database": oidc.DB, "filter": {}, "collection": oidc.COLL,
           "username": {"1.2": USER, "1.3": USER, "1.4": SECOND, "1.8": "test_machine"}.get(case, ""),
           "multiple": case in ("1.3", "1.4", "1.5"), "clientId": case != "1.8",
           "allowed": [] if case == "1.6" else ["example.invalid"] if case in ("1.6b", "1.7", "1.7b") else ["127.0.0.1"],
           "retryReads": False, "controls": []}
    expected = {"wire": START, "results": ["ok"], "events": READ, "callbacks": [True],
                "refresh": [False], "counts": [], "stored": []}
    if case in FIRST:
        key = "principal"
    elif case in BLOCKED:
        key = "uri" if case in ("1.7", "1.7b") else "hosts"
        expected.update(wire=[], results=["config"], events=[], callbacks=[], refresh=[])
    elif case == "1.5":
        key = "ambiguous"
        expected.update(wire=["principal"], results=["auth"], events=[], callbacks=[], refresh=[])
    elif case == "2.2":
        key = "invalid"
        expected.update(wire=["principal"], results=["invalid"], events=[])
    elif case == "3.1":
        key = "speculate"
        req["controls"] = [oidc.control("find", close=True), oidc.control("saslStart")]
        expected.update(wire=[*START, "speculative", "find"], results=["network", "ok"],
                        events=FAILED + READ, counts=[1, 0])
    elif case == "3.2":
        key = "cold"
        req["controls"] = [oidc.control("saslStart")]
        expected.update(wire=["principal"], results=["auth"], events=[], callbacks=[], refresh=[], counts=[1])
    elif case in REAUTH:
        key = "reauth"
        req["controls"] = [None, oidc.control("find")]
        expected.update(wire=[*START, "find", "token", "find"], results=["ok", "ok"],
                        events=READ + FAILED + READ, callbacks=[True, True], refresh=[False, True], counts=[1])
        if case == "4.2":
            key = "restart"
            expected.update(wire=[*START, "find", *START], refresh=[False, False])
        if case == "4.4":
            key = "refused"
            expected.update(wire=[*START, "find", "token", "principal", "continue"], results=["ok", "auth"],
                            events=READ + FAILED, callbacks=[True] * 3, refresh=[False, True, False])
    else:
        raise ValueError("unknown OIDC example")
    step = Check("find", req, ("client.oidc_human_" + key,), expected)
    return Program("human_oidc_" + case.replace(".", "_"), (step,), fail_points.PROFILE, SUITE, CASES.index(case))


def histories():
    return [history(case) for case in (*CASES, *CONSTRUCTORS)]
