"""Public change stream calls on a quiescent replica between scheduled writes."""

from dataclasses import replace

from .client import Call, Client, event
from .streams import Change, event as change_event
from .terms import Bind, Contains, Kind, Long, Ref, fail, require


class WatchClient(Client):
    def __init__(self, name):
        super().__init__("stream_" + name)
        self.insert([{"_id": 0}])
        self.lsid = Ref("reader")
        self.cursor = Ref("stream")
        self.opened = False
        self.token = None

    def stream(self, api, rule, *, request=None, commands=(), success=True, absent=(), **result):
        body = {"api": "mongoc_" + api, **(request or {})}
        rules = (rule, "client.monitor") if commands else (rule,)
        command = commands[0]["name"] if commands else None
        expected = Contains({"events": list(commands), "success": success, **result}, ("error", *absent))
        self.calls.append(Call(rules, command, body, expected))

    def batch(self, cursor, count):
        self.token = Ref("batch" + str(len(self.calls)))
        return [{"id": cursor, "count": count, "postBatchResumeToken": Bind(self.token.name, Kind.TOKEN)}]

    def check_token(self):
        require(self.opened and self.token, "no cached position")
        self.stream("change_stream_get_resume_token", "client.stream_token", token=self.token)

    def status(self, failed=False):
        if failed:
            self.stream("change_stream_error_document", "client.stream_error", hasError=True,
                        message=Kind.NONEMPTY, reply=fail())
        else:
            self.stream("change_stream_error_document", "client.stream_status", hasError=False,
                        absent=("message", "reply"))

    def watch(self, extra=None, *, lookup=False, invalid=False):
        require(not self.opened, "one live stream")
        stage = {"fullDocument": "updateLookup"} if lookup else {}
        opts = {**stage, "batchSize": 1, "maxAwaitTimeMS": Long(250)}
        pipeline = extra or []
        cmd = {"aggregate": self.collection, "pipeline": [{"$changeStream": stage}, *pipeline],
               "cursor": {"batchSize": 1}, "lsid": {"id": Bind(self.lsid.name, Kind.UUID4)}}
        args = {"collection": self.collection, "pipeline": pipeline, "opts": opts}
        expected = {}
        if not invalid:
            args["observeStream"] = True
            expected["batches"] = self.batch(Bind(self.cursor.name, Kind.LIVE_CURSOR), 0)
        self.stream("collection_watch", "client.stream_bad_stage" if invalid else "client.stream_watch",
                    request=args, commands=[event(cmd, ("maxTimeMS", "maxAwaitTimeMS"))], **expected)
        self.opened = True
        self.lookup = lookup
        self.status(invalid)
        if not invalid:
            self.check_token()

    def next(self, change=None):
        require(self.opened and self.token, "no live cursor")
        cmd = {"getMore": self.cursor, "collection": self.collection, "batchSize": Long(1),
               "maxTimeMS": Long(250), "lsid": {"id": self.lsid}}
        result = {}
        if change:
            ns = {"db": "contract", "coll": self.collection}
            result["event"] = change_event(change, ns, Kind.TOKEN, Kind.LOGICAL_TIME, self.lookup,
                                           self.data.get(change.key))
        self.stream("change_stream_next", "client.stream_event" if change else "client.stream_empty",
                    request={"observeStream": True}, commands=[event(cmd, ("maxAwaitTimeMS", "readConcern"))],
                    success=change is not None, absent=() if change else ("event",),
                    batches=self.batch(self.cursor, int(change is not None)), **result)
        self.status()
        self.check_token()

    def finish(self):
        require(self.opened, "watch before closing")
        if self.token:
            cmd = {"killCursors": self.collection, "cursors": [self.cursor], "lsid": {"id": self.lsid}}
            self.stream("change_stream_destroy", "client.stream_close", commands=[event(cmd)])
        else:
            self.stream("change_stream_destroy", "client.stream_error")
        self.opened = False
        self.find({}, sort={"_id": 1})
        return replace(super().finish(), profile="replica")


def histories():
    c = WatchClient("lifecycle")
    c.watch(lookup=True)
    c.next()
    original = {"_id": 1, "v": 6, "fixed": "x" * 100}
    c.insert([original])
    c.next(Change("insert", 1, None, original))
    c.update({"_id": 1}, {"$inc": {"v": 1}})
    changed = {**original, "v": 7}
    c.next(Change("update", 1, original, changed))
    c.delete({"_id": 1})
    c.next(Change("delete", 1, changed, None))
    c.next()
    yield c.finish()

    c = WatchClient("filter")
    c.watch([{"$match": {"operationType": "delete"}}])
    row = {"_id": 1}
    c.insert([row])
    c.next()
    c.delete(row)
    c.next(Change("delete", 1, row, None))
    yield c.finish()

    c = WatchClient("invalid")
    c.watch([{"$changeStream": {}}], invalid=True)
    yield c.finish()
