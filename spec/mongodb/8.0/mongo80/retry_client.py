"""Eligibility and lost acknowledgments through the C driver's retry loop."""

from copy import deepcopy
from dataclasses import replace

from .histories import seed
from .session_client import SessionClient
from .terms import Contains, Long, Number, ok, require


class RetryClient(SessionClient):
    def __init__(self, name, drop=None):
        super().__init__("retry_" + name)
        self.start(causalConsistency=False)
        self.drop = drop
        self.number = 0

    def call(self, *args, **kwargs):
        super().call(*args, **kwargs)
        call = self.calls.pop()
        require(self.active and call.expect.fields["success"], "explicit session success history")
        require(call.command in ("insert", "update", "delete", "find"), "retry domain")
        [event] = call.expect.fields["events"]
        old = event["command"]
        eligible = call.command != "find" and not call.request["api"].endswith(("update_many", "delete_many"))
        fields = {**old.fields}
        absent = (*old.absent, "autocommit", "startTransaction")
        rules = [key for key in call.rules if key != "client.explicit"]
        if eligible:
            self.number += 1
            fields["txnNumber"] = Long(self.number)
            absent = tuple(k for k in absent if k != "txnNumber")
            rules.append("client.retry_id")
        else:
            rules.append("client.retry_excluded")
        event = {**event, "command": Contains(fields, absent)}
        request = call.request
        expected = {**call.expect.fields, "events": [event]}
        if self.drop == call.command:
            require(eligible, "only eligible attempts can be retried")
            result = expected["reply"].fields
            key = {"insert": "insertedCount", "update": "matchedCount", "delete": "deletedCount"}[call.command]
            counts = {"n": Number(result[key], True)}
            if call.command == "update":
                counts["nModified"] = Number(result["modifiedCount"], True)
            # The first server success is a separate obligation. The client
            # sees only the retry's reply and must report the model result.
            expected["interruptedReply"] = ok(**counts)
            expected["events"].append(deepcopy(event))
            request = {**request, "dropReply": self.drop}
            rules.append("client.retry_lost")
            self.drop = None
        self.calls.append(replace(call, request=request, rules=tuple(rules),
                                  expect=Contains(expected, call.expect.absent)))

    def finish(self):
        require(self.drop is None, "unused connection fault")
        self.end()
        return replace(super().finish(), retry_writes=True)


def histories():
    c = RetryClient("eligibility")
    c.insert(seed(), many=True)
    c.update({"group": 1}, {"$inc": {"v": 2}}, many=True)
    c.update({"_id": 1}, {"$inc": {"v": 1}})
    c.update({"_id": 2}, {"_id": 2, "group": 0, "v": -1}, replace=True)
    c.delete({"group": 0}, many=True)
    c.delete({"_id": 1})
    c.find({}, sort={"_id": 1})
    yield c.finish()

    for operation in ("insert", "batch", "update", "delete"):
        c = RetryClient("lost_" + operation, "insert" if operation == "batch" else operation)
        if operation == "insert":
            c.insert([{"_id": 1}])
        else:
            c.insert(seed(), many=True, ordered=False)
        if operation == "update":
            c.update({"_id": 1}, {"$inc": {"v": 5}})
        if operation == "delete":
            c.delete({"_id": 2})
        c.find({}, sort={"_id": 1})
        yield c.finish()
