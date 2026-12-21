"""Unavailable auditing and unprivileged access on self-managed profiles."""

from .client import ClientHistory
from .locks import admin
from .secure import Access, handshake
from .terms import Contains, History, Kind, Number

MESSAGE = {"logApplicationMessage": "private audit check"}


def unavailable():
    # The prerequisites do not prescribe an error number. In particular,
    # an unavailable command cannot establish a specific access decision.
    return Contains({"ok": Number(0), "errmsg": Kind.NONEMPTY})


def configuration():
    read = admin("audit.read", {"getAuditConfig": 1}, unavailable())
    update = admin("audit.write", {"setAuditConfig": 1,
                                   "filter": {"atype": {"$in": ["createCollection", "dropCollection"]}},
                                   "auditAuthorizationSuccess": False}, unavailable())
    return History("audit_disabled", (read, update, read))


def no_role():
    live, = handshake().steps
    post = admin("audit.deny", MESSAGE, unavailable())
    return History("audit_no_role", (live, post, live), "secure")


def denied():
    user = Access()
    user.bootstrap()
    before = user.calls[-1]
    user.send("client.audit_deny", "admin", dict(MESSAGE), unavailable(), allowed=False)
    user.record(before)
    return ClientHistory("driver-audit_denied", tuple(user.calls), profile="secure")
