"""Deprecated logout transitions on one private TLS connection."""

from .client import ClientHistory
from .secure import Access, handshake
from .terms import Contains, History, Step, fail, ok


def anonymous():
    return ok(authInfo=Contains({"authenticatedUsers": [], "authenticatedUserRoles": []},
                                ("authenticatedUserPrivileges",)))


def empty():
    live, = handshake().steps
    rules = ("wire.frame", "wire.body", "logout.empty")
    status = Step(rules, {"connectionStatus": 1, "$db": "admin"}, anonymous())
    logout = Step(rules, {"logout": 1, "$db": "admin"}, ok())
    return History("logout_empty", (live, status, logout, status), "secure")


def reader():
    user = Access()
    db = user.accounts.database
    roles = user.accounts.roles
    user.bootstrap()
    user.administer(roles.write, "createRole", "view", roles=[], privileges=[roles.resource("reports", "find")])
    user.administer(user.accounts.create, "viewer", roles=["view"])
    user.connect("viewer")
    user.read()
    for authenticated in (True, False):
        rule = "client.logout" if authenticated else "client.logout_denied"
        user.send(rule, db, {"logout": 1}, ok() if authenticated else fail(13), allowed=authenticated)
        user.principal = None
        user.grants.clear()
        user.send("client.logout", "admin", {"connectionStatus": 1}, anonymous())
        user.send("client.logout", db, {"find": "reports", "filter": {}}, fail(13), allowed=False)
    user.connect("viewer")
    user.read()
    return ClientHistory("driver-logout_reader", tuple(user.calls), profile="secure")
