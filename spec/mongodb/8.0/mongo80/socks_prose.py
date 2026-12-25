"""Closed, symbolic versions of the 11 published driver connection strings."""

from . import replica
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, require

SUITE = "socks-client"
SOURCE = "drivers/socks5-support/tests/README.md"
FORMS = ("uri", "options")
# Rows 9 and 11 intentionally repeat earlier option combinations.
# (direct mapping, proxy requires authentication, credential class)
TABLE = (
    (True, True, "absent"), (True, False, "absent"),
    (False, True, "absent"), (False, False, "absent"),
    (True, True, "unrecognized"), (True, False, "unrecognized"), (False, False, "unrecognized"),
    (True, True, "accepted"), (True, False, "absent"),
    (False, True, "accepted"), (False, False, "absent"),
)


def program(row, form, tls, *, protocol=False):
    require(type(row) is int and 1 <= row <= len(TABLE) and form in FORMS and type(tls) is bool,
            "published client configuration")
    direct, protected, credential = TABLE[row - 1]
    success = not protected or credential == "accepted"
    req = {"observer": "java", "row": row, "direct": direct, "protected": protected, "form": form,
           "credential": credential, "tls": tls, "database": "admin", "command": {"hello": 1}}
    expected = {"created": True, "attempted": True, "forwarded": success,
                "events": ["start", "success"] if success else [], "result": "ok" if success else "network"}
    if success:
        expected.update(writable=True, set=replica.SET_NAME)
    key = "client.socks_" + ("hello" if success else "refused")
    if protocol:
        require(row in (2, 8) and not tls and form == "uri", "handshake controls")
        expected.update(methods=[[0]] if credential == "absent" else [[0, 2]], names=["localhost"])
        key = "client.socks_methods"
    name = "socks_" + str(row) + "_" + form + ("_tls" if tls else "_clear") + ("_methods" if protocol else "")
    return Program(name, (Check("hello", req, (key,), Contains(expected)),),
                   replica.SECURE if tls else "replica", SUITE, row)


def histories():
    return ([program(i, form, tls) for i in range(1, 12) for form in FORMS for tls in (False, True)]
            + [program(i, "uri", False, protocol=True) for i in (2, 8)])
