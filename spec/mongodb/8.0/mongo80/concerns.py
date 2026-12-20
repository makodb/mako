"""Standalone acknowledgment requests followed by same-connection state reads."""

from . import writes as effects
from .client import Client
from .model import Model
from .terms import Contains, Kind


def writes():
    for w, journal in ((0, None), (0, False), (1, None), (1, False)):
        name = f"writes_{w}_{journal}"
        m = Model("concern-" + name, name)
        c = m.collection
        concern = {"w": w}
        if journal is not None:
            concern.update(j=journal, wtimeout=2000)
        flags = 0 if w else 2

        def issue(command, sequence):
            m.issue({**command, "writeConcern": concern}, sequence=sequence, flags=flags)

        issue({"insert": c, "documents": [{"_id": 1}, {"_id": 2}]}, "documents")
        issue({"update": c, "updates": [{"q": {"_id": 1}, "u": {"$set": {"v": 3}}}]}, "updates")
        issue({"delete": c, "deletes": [{"q": {"_id": 2}, "limit": 1}]}, "deletes")
        m.issue({"find": c, "sort": {"_id": 1}})
        issue({"insert": c, "documents": [{"_id": 3}, {"_id": 1}, {"_id": 4}],
               "ordered": True}, "documents")
        m.issue({"find": c, "sort": {"_id": 1}})
        yield m.finish()


def clients():
    c = Client("unacknowledged")
    wc = {"w": 0}
    opts = {"writeConcern": wc}

    def issue(api, args, request):
        command = next(iter(request))
        transition = {"insert": effects.insert, "update": effects.update, "delete": effects.delete}
        transition[command](c.data, request, set())
        event = {**request, **opts}
        if command in ("update", "delete"):
            key = command + "s"
            event[key] = [Contains(row) for row in request[key]]
        c.call(api, {**args, "opts": opts}, ("client.unack",), [event], reply={}, absent=("lsid",))

    for doc in ({"_id": 1}, {"_id": 2}, {"_id": 1, "v": 5}):
        issue("insert_one", {"document": doc}, {"insert": c.collection, "documents": [doc]})
    c.find({}, sort={"_id": 1})
    one = {"_id": 1}
    change = {"$set": {"v": 6}}
    issue("update_one", {"filter": one, "update": change},
          {"update": c.collection, "updates": [{"q": one, "u": change}]})
    issue("delete_one", {"filter": {"_id": 2}},
          {"delete": c.collection, "deletes": [{"q": {"_id": 2}, "limit": 1}]})
    c.find({}, sort={"_id": 1})
    yield c.finish()

    c = Client("invalid_concern")
    for i, invalid in enumerate(({"w": 0, "j": True}, {"w": -1}, {"j": 1}, {"wtimeout": -1})):
        args = {"document": {"_id": i}, "opts": {"writeConcern": invalid}}
        c.call("insert_one", args, ("client.concern_invalid",), [], local_command="insert",
               success=False, error=Contains({"domain": "command", "invalidArgument": True,
                                              "message": Kind.NONEMPTY}))
    c.find({})
    yield c.finish()
