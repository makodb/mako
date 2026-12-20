"""A new local one-voter set, bootstrapped from the deployment's own port."""

from .terms import Contains, History, Number, Ref, Step, ok

SET_NAME = "specRS"
BOOTSTRAP = "replica-init"
MEMBER = Ref("member")


def bootstrap():
    member = {"_id": 0, "host": MEMBER}
    config = {"_id": SET_NAME, "members": [member]}
    result = Contains({"_id": SET_NAME, "members": [Contains(member)]})
    status = Contains({"_id": 0, "name": MEMBER, "self": True, "state": 1, "stateStr": "PRIMARY"})

    def admin(rule, request, expect, pending=None):
        return Step(("wire.frame", "wire.body", rule), {**request, "$db": "admin"},
                    expect, pending=pending)

    return History(BOOTSTRAP, (
        admin("replica.initiate", {"replSetInitiate": config}, ok()),
        admin("replica.primary", {"hello": 1},
              ok(isWritablePrimary=True, setName=SET_NAME, hosts=[MEMBER], primary=MEMBER, me=MEMBER,
                 logicalSessionTimeoutMinutes=Number(30, True)),
              pending=ok(isWritablePrimary=False)),
        admin("replica.config", {"replSetGetConfig": 1}, ok(config=result)),
        admin("replica.status", {"replSetGetStatus": 1}, ok(set=SET_NAME, myState=1, members=[status])),
    ), "replica")
