"""Top-level fragments, bounded synthetic strings and continuation points."""

from dataclasses import replace

from .stream_client import WatchClient
from .streams import CURSOR, WIRE, Images, Stream, empty_batch
from .terms import Bind, Contains, Kind, OneOf, Ref, RepeatedText, Step, fail, ok, require

MIB = 1024 * 1024
STAGE = {"$changeStreamSplitLargeEvent": {}}
MANUAL_SIZE = 16 * MIB - 1024
DRIVER_SIZE = 10 * MIB
PROJECTED = {"left": 5, "right": 5, "large": 12}


def projection(widths):
    return {"$project": {key: {"$concat": ["$fullDocument.v"] * count} for key, count in widths.items()}}


def partition(widths):
    # Every field is an exact multiple of 1 MiB. Metadata and token reserve
    # fit in the unused MiB. Only cases with a unique maximal packing here.
    require(widths == PROJECTED and all(type(n) is int for n in widths.values()), "reviewed projection")
    ordered = sorted(widths, key=widths.get)
    fields = [{}, {}]
    page = used = 0
    for key in ordered:
        size = widths[key]
        if used + size >= 16:
            require(used + size > 16 and page == 0, "strictly oversized pair")
            page, used = 1, 0
        used += size
        fields[page][key] = RepeatedText("x", size * MIB)
    return fields


class Split(Stream):
    def __init__(self, name, stages=(STAGE,), *, images=Images()):
        super().__init__("split_" + name, database="catalog_split_" + name, images=images)
        self.tail = list(stages)
        self.fragments = {}
        self.piece = 0

    def _watch(self, options):
        request = super()._watch(options)
        request["pipeline"].extend(self.tail)
        return request

    def open(self, **options):
        super().open(**options)
        self.piece = 0
        rules = ["split.pipeline"] if STAGE in self.tail else []
        if options:
            ref = options["resumeAfter"]
            require(ref in self.fragments, "fragment resume token")
            self.piece = self.fragments[ref]
            rules.append("split.resume")
        step = self.model.steps[-1]
        self.model.steps[-1] = replace(step, rules=(*step.rules, *rules))

    def receive(self, item, rule):
        req = self._request()
        cursor = Contains({"id": self.handle, "ns": self.ns, "nextBatch": [item],
                           "postBatchResumeToken": Kind.TOKEN})
        self.model.steps.append(Step((*CURSOR, "stream.await", rule), req, ok(cursor=cursor),
                                     pending=empty_batch(req)))

    def ordinary(self, *, projected=False):
        require(self.piece == 0 and self.index < len(self.log), "unsplit event at a boundary")
        entry = self.log[self.index]
        require(entry.operation == "insert", "ordinary insertion")
        if projected:
            body = entry.after["v"]
            require(body == "x", "small projected insertion")
            row = {"_id": Bind("following", Kind.TOKEN, fresh=True),
                   **{key: body * count for key, count in PROJECTED.items()}}
            self.receive(row, "split.small")
            self.index += 1
        else:
            self.next()
            last = self.model.steps[-1]
            cursor = last.expect.fields["cursor"]
            item, = cursor.fields["nextBatch"]
            item = replace(item, absent=(*item.absent, "splitEvent"))
            reply = ok(cursor=replace(cursor, fields={**cursor.fields, "nextBatch": [item]}))
            self.model.steps[-1] = replace(last, rules=(*last.rules, "split.small"), expect=reply)

    def fragment(self, parts, rule):
        require(self.index < len(self.log) and len(parts) in (2, 3)
                and 0 <= self.piece < len(parts), "pending large event")
        ordinal = self.piece + 1
        token = Ref(f"part{self.index}_{ordinal}", Kind.TOKEN)
        document = {"_id": Bind(token.name, Kind.TOKEN, fresh=True),
                    "splitEvent": {"fragment": ordinal, "of": len(parts)}, **parts[self.piece]}
        self.receive(document, rule)
        self.piece = ordinal % len(parts)
        if not self.piece:
            self.index += 1
        self.positions[token] = self.index
        self.fragments[token] = self.piece
        return token

    def oversized(self, *, unsplit):
        req = self._request()
        rule = "split.unsplit" if unsplit else "split.indivisible"
        self.model.steps.append(Step((*WIRE, "stream.await", rule), req,
                                     fail(10334) if unsplit else fail(), pending=empty_batch(req)))
        req = {"killCursors": self.collection, "cursors": [self.handle], "$db": self.database}
        replies = OneOf((ok(cursorsKilled=[self.handle], cursorsNotFound=[], cursorsAlive=[], cursorsUnknown=[]),
                         ok(cursorsKilled=[], cursorsNotFound=[self.handle], cursorsAlive=[], cursorsUnknown=[])))
        self.model.steps.append(Step((*WIRE, "stream.cleanup"), req, replies))
        self.handle = None


def invalid():
    change = {"$changeStream": {}}
    for index, pipeline in enumerate(([STAGE], [change, STAGE, {"$match": {"operationType": "insert"}}],
                                      [change, STAGE, STAGE])):
        s = Split("invalid_" + str(index))
        req = {**s._watch({}), "pipeline": pipeline}
        s.model.steps.append(Step((*WIRE, "split.placement"), req, fail()))
        yield s.finish()


def projected():
    s = Split("projected", [projection(PROJECTED), STAGE])
    s.open()
    s.write("insert", 1, {"v": RepeatedText("x", MIB)})
    parts = partition(PROJECTED)
    first = s.fragment(parts, "split.projected")
    s.close()
    s.open(resumeAfter=first)
    final = s.fragment(parts, "split.projected")
    s.close()
    s.write("insert", 2, {"v": "x"})
    s.open(resumeAfter=final)
    s.ordinary(projected=True)
    s.empty()
    s.close()
    return s.finish()


def manual():
    s = Split("manual", images=Images("required", "required"))
    s.write("insert", 1, {"largeField": RepeatedText("a", MANUAL_SIZE)})
    s.model.issue({"collMod": s.collection, "changeStreamPreAndPostImages": {"enabled": True}})
    s.open()
    s.write("update", 1, {"$set": {"largeField": RepeatedText("b", MANUAL_SIZE)}})
    change = s.log[-1]
    require(change.captured and change.before != change.after, "recorded pre-image")
    description = Contains({"updatedFields": {"largeField": change.after["largeField"]},
                            "removedFields": [], "truncatedArrays": []})
    parts = [{"operationType": "update", "documentKey": {"_id": change.key},
              "wallTime": Kind.WALL_TIME, "clusterTime": Kind.LOGICAL_TIME,
              "ns": s.namespace, "fullDocument": change.after},
             {"fullDocumentBeforeChange": change.before}, {"updateDescription": description}]
    for _ in parts:
        s.fragment(parts, "split.images")
    s.empty()
    s.close()
    return s.finish()


def histories():
    yield from invalid()
    s = Split("small")
    s.open()
    s.write("insert", 1, {"k": 1})
    s.ordinary()
    s.close()
    yield s.finish()
    yield projected()
    yield manual()
    for unsplit in (False, True):
        pipeline = [projection(PROJECTED)] if unsplit else [projection({"large": 20}), STAGE]
        s = Split("oversize_" + str(unsplit), pipeline)
        s.open()
        s.write("insert", 1, {"v": RepeatedText("x", MIB)})
        s.oversized(unsplit=unsplit)
        yield s.finish()


def clients():
    # Driver specification, change-streams test 19. Start with no seed so
    # the unfiltered updateOne has exactly one possible target.
    c = WatchClient("split", seed=None)
    cmd = {"create": c.collection, "changeStreamPreAndPostImages": {"enabled": True}}
    reply = c.catalog.transition(cmd, "contract", c.collection, c.data, set())
    c.call("write_command_with_opts", {"command": cmd}, ("client.write_command",), [cmd], reply=reply)
    c.insert([{"_id": 1, "value": RepeatedText("q", DRIVER_SIZE)}])
    c.watch([STAGE], images=Images(before="required"))
    c.update({}, {"$set": {"value": RepeatedText("z", DRIVER_SIZE)}})
    for ordinal in (1, 2):
        c.receive(Contains({"_id": Kind.TOKEN, "splitEvent": {"fragment": ordinal, "of": 2}}),
                  ("client.split",))
    yield c.finish()
