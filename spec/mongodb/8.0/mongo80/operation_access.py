"""Authorization and idle connections for the currentOp command on one private primary."""

from dataclasses import replace

from . import replica, secure
from .client import ClientHistory
from .terms import Contains, Elements, FreshPassword, GrantedActions, fail, ok


SUITE = "operation-access"
LIMITED = "activity"
OBSERVER = "viewer"
ACCOUNT = "client.operation_accounts"
RESTRICTED = "client.operation_own"
MONITOR = "client.operation_all"
COMMAND = "currentOp"
ROLE = {"db": "admin", "role": "clusterMonitor"}


def principal(user):
    return [{"user": user, "db": "admin"}]


def authorized(owner, user, slot):
    owner.login("admin", user, slot)
    roles, actions = ([ROLE], GrantedActions(("inprog",))) if user == OBSERVER else ([], [])
    auth = {"authenticatedUsers": principal(user), "authenticatedUserRoles": roles,
            "authenticatedUserPrivileges": actions}
    owner.send(ACCOUNT, "admin", {"connectionStatus": 1, "showPrivileges": True}, ok(authInfo=Contains(auth)))


def run():
    a = secure.Access(replica=True)
    denied = replace(fail(13), absent=("inprog",))
    a.send("client.local_admin", "admin", {"createUser": secure.ADMIN, "pwd": FreshPassword(),
           "mechanisms": [secure.SHA256], "roles": ["userAdminAnyDatabase"]}, ok())
    a.send(RESTRICTED, "admin", {COMMAND: 1, "$ownOps": True}, denied, allowed=False)
    a.connect(secure.ADMIN)
    for name, roles in ((LIMITED, []), (OBSERVER, [ROLE])):
        a.send(ACCOUNT, "admin", {"createUser": name, "pwd": FreshPassword(),
               "mechanisms": [secure.SHA256], "roles": roles}, ok())

    def limited():
        caller = Contains({"effectiveUsers": principal(LIMITED), "active": True})
        for own in (False, True, 1):
            cmd = {COMMAND: 1, "$ownOps": own}
            a.send(RESTRICTED, "admin", cmd, ok(inprog=Elements(caller, minimum=1)) if own else denied,
                   allowed=bool(own))
        a.send(RESTRICTED, "admin", {COMMAND: 1}, denied, allowed=False)
        a.send(RESTRICTED, "admin", {COMMAND: 1, "$ownOps": True, "$all": True},
               ok(inprog=Elements(Contains({"effectiveUsers": principal(LIMITED)}), minimum=1, some=caller)))

    authorized(a, LIMITED, 1)
    limited()
    authorized(a, OBSERVER, 2)
    # The first connection remains open but idle while the second one inspects it.
    for show in (False, True, False):
        cmd = {COMMAND: 1, "$ownOps": False, "$all": show, "active": False}
        peer = Contains({"active": False, "effectiveUsers": principal(LIMITED)})
        rows = Elements(Contains({"active": False}), minimum=1, some=peer) if show else []
        a.send(MONITOR, "admin", cmd, ok(inprog=rows))
    local = Contains({"active": True, "effectiveUsers": principal(OBSERVER)})
    a.send(MONITOR, "admin", {COMMAND: 1, "$ownOps": True}, ok(inprog=Elements(local, minimum=1)))
    a.slot, a.principal = 1, LIMITED
    limited()
    return ClientHistory("driver-operation_access", tuple(a.calls), replica.SECURE)
