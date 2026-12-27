"""Public change stream calls on a quiescent replica between scheduled writes."""

from dataclasses import replace

from .client import Call, Client, event
from .streams import Change, Images, event as change_event
from .terms import Bind, CollectionOf, Contains, IfPresent, Kind, Long, NamespaceIn, Ref, fail, ok, require


class WatchClient(Client):
    def __init__(self, name, *, seed=0):
        super().__init__("stream_" + name)
        if seed is not None:
            self.insert([{"_id": seed}])
        self.lsid = Ref("reader")
        self.cursor = Ref("stream")
        self.opened = False
        self.token = None

    def stream(self, api, rule, *, request=None, commands=(), success=True, absent=(), extra_rules=(), **result):
        body = {"api": "mongoc_" + api, **(request or {})}
        rules = (rule, *extra_rules)
        if commands:
            rules += ("client.monitor",)
        command = commands[0]["name"] if commands else None
        expected = Contains({"events": list(commands), "success": success, **result}, ("error", *absent))
        self.calls.append(Call(rules, command, body, expected))

    def batch(self, cursor, count, *, opening=False):
        self.token = Ref("batch" + str(len(self.calls)))
        ns = self.ns
        if opening and type(ns) is Ref:
            ns = Bind(ns.name, NamespaceIn(self.db))
        return [{"id": cursor, "ns": ns, "count": count, "postBatchResumeToken": Bind(self.token.name, Kind.TOKEN)}]

    def command(self, cmd, absent=()):
        return {**event(cmd, absent), "database": self.db}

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

    def watch(self, extra=None, *, lookup=False, invalid=False, batch_size=1, scope="collection",
              images=Images(), namespace_binding="watchNamespace"):
        require(not self.opened, "one live stream")
        require(scope in ("collection", "database", "client"), "public watch scope")
        self.db = "admin" if scope == "client" else "contract"
        self.ns = self.db + "." + self.collection if scope == "collection" else Ref(namespace_binding)
        self.source = self.collection if scope == "collection" else CollectionOf(self.ns, self.db)
        require(type(batch_size) is int and batch_size in (0, 1, 3, 5), "registered initial batch size")
        self.batch_size = batch_size
        stage = images.stage(lookup)
        self.images = images
        opts = {**stage, "batchSize": batch_size, "maxAwaitTimeMS": Long(250)}
        pipeline = extra or []
        if scope == "client":
            stage["allChangesForCluster"] = True
        cmd = {"aggregate": self.collection if scope == "collection" else 1,
               "pipeline": [{"$changeStream": stage}, *pipeline],
               "cursor": {"batchSize": batch_size}, "lsid": {"id": Bind(self.lsid.name, Kind.UUID4)}}
        args = {"pipeline": pipeline, "opts": opts}
        if scope == "collection":
            args["collection"] = self.collection
        elif scope == "database":
            args["database"] = self.db
        expected = {}
        if not invalid:
            args["observeStream"] = True
            expected["batches"] = self.batch(Bind(self.cursor.name, Kind.LIVE_CURSOR), 0, opening=True)
        rule = {"collection": "client.stream_watch", "database": "client.database_watch",
                "client": "client.cluster_watch"}[scope]
        self.stream(scope + "_watch", "client.stream_bad_stage" if invalid else rule,
                    extra_rules=("client.image_options",) if images != Images() else (),
                    request=args, commands=[self.command(cmd, ("maxTimeMS", "maxAwaitTimeMS"))], **expected)
        self.opened = True
        self.lookup = lookup
        self.status(invalid)
        if not invalid:
            self.check_token()

    def continuation(self, cursor):
        cmd = {"getMore": cursor, "collection": self.source,
               "maxTimeMS": Long(250), "lsid": {"id": self.lsid}}
        absent = ["maxAwaitTimeMS", "readConcern"]
        if self.batch_size:
            cmd["batchSize"] = Long(self.batch_size)
        else:
            absent.append("batchSize")
        return self.command(cmd, tuple(absent))

    def next(self, change=None):
        require(self.opened and self.token, "no live cursor")
        expected = None
        if change:
            ns = {"db": "contract", "coll": self.collection}
            expected = change_event(change, ns, Kind.TOKEN, Kind.LOGICAL_TIME, self.lookup,
                                    self.data.get(change.key), self.images)
        self.receive(expected)

    def receive(self, expected, extra_rules=()):
        match = expected is not None
        result = {"event": expected} if match else {}
        self.stream("change_stream_next", "client.stream_event" if match else "client.stream_empty",
                    request={"observeStream": True}, commands=[self.continuation(self.cursor)],
                    success=match, absent=() if match else ("event",), extra_rules=extra_rules,
                    batches=self.batch(self.cursor, int(match)), **result)
        self.status()
        self.check_token()

    def resume_on_loss(self, change):
        require(self.opened and self.token and self.batch_size == 0 and not self.lookup
                and change.operation == "insert", "one pending insert on an immediate watch")
        previous = self.cursor
        ns = {"db": "contract", "coll": self.collection}
        lost = change_event(change, ns, Bind("lostToken", Kind.TOKEN), Bind("lostTime", Kind.LOGICAL_TIME))
        reply = ok(cursor=Contains({"id": previous, "ns": "contract." + self.collection,
                                    "nextBatch": [lost], "postBatchResumeToken": Kind.TOKEN}))
        cleanup = event({"killCursors": self.collection, "cursors": [previous], "lsid": {"id": self.lsid}})
        reopen = event({"aggregate": self.collection, "lsid": {"id": self.lsid},
                        "pipeline": [{"$changeStream": {"resumeAfter": self.token}}],
                        "cursor": {"batchSize": 0}}, ("maxAwaitTimeMS", "maxTimeMS"))
        self.cursor = Ref("resumed")
        commands = [self.continuation(previous), IfPresent(cleanup), reopen,
                    self.continuation(Bind(self.cursor.name, Kind.LIVE_CURSOR))]
        first = {"id": self.cursor, "ns": self.ns, "count": 0, "postBatchResumeToken": Kind.TOKEN}
        self.stream("change_stream_next", "client.stream_resume", commands=commands,
                    request={"observeStream": True, "dropReply": "getMore"},
                    interruptedReply=reply, event=change_event(change, ns, Ref("lostToken"), Ref("lostTime")),
                    batches=[first, *self.batch(self.cursor, 1)])
        self.status()
        self.check_token()

    def close(self):
        require(self.opened, "watch before closing")
        if self.token:
            cmd = {"killCursors": self.source, "cursors": [self.cursor], "lsid": {"id": self.lsid}}
            self.stream("change_stream_destroy", "client.stream_close", commands=[self.command(cmd)])
        else:
            self.stream("change_stream_destroy", "client.stream_error")
        self.opened = False

    def finish(self):
        self.close()
        self.find({}, sort={"_id": 1})
        return replace(super().finish(), profile="replica")


def histories():
    for scope in ("database", "client"):
        c = WatchClient(scope)
        c.watch(scope=scope)
        row = {"_id": 1, "region": "east"}
        c.insert([row])
        c.next(Change("insert", 1, None, row))
        c.next()
        yield c.finish()

    c = WatchClient("resume")
    c.watch(batch_size=0)
    row = {"_id": 1, "v": 3}
    c.insert([row])
    c.resume_on_loss(Change("insert", 1, None, row))
    c.next()
    yield c.finish()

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
