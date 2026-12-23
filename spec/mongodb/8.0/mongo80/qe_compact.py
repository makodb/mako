"""Compaction by the public C client, with independent opaque reference values."""

from dataclasses import dataclass, replace

from . import qe_crud as crud, qe_explicit as x, qe_range as r, queryable as q
from .terms import Contains, Kind, TextIncludes, fail, ok, require


COMMAND = "compactStructuredEncryptionData"
MISSING = "'compactStructuredEncryptionData.compactionTokens' is missing"
RANGE = r.Domain("Int")
EQUALITY = "equality"
PLAIN = "plain"
INDEX = "range"
COMPACT = "client.qe_compact"
REJECT = "client.qe_compact_plain"
AFTER = "client.qe_compact_data"


def tokens(inputs):
    values = q.vault.decoded(inputs[0]["compaction"])
    first = values[EQUALITY][q.INDEXED]
    second = values[EQUALITY]["encryptedUnindexed"]
    anchor = values[INDEX][RANGE.path]["anchorPaddingToken"]
    require(values == {EQUALITY: {q.INDEXED: first, "encryptedUnindexed": second},
                       INDEX: {RANGE.path: {"ecoc": first, "anchorPaddingToken": anchor}}}
            and all(Kind.BINARY.accepts(v) and len(v.data) == 32 for v in (first, second, anchor)),
            "public compaction vectors")
    return values


def succeeded(step):
    fields = step.expect.fields
    replies = [{"name": event["name"], "reply": ok()} for event in fields["events"]]
    return replace(step, rules=(*step.rules, "client.qe_compact_apm"),
                   request={**step.request, "observeWriteResult": True},
                   expect=replace(step.expect, fields={**fields, "succeeded": replies}))


@dataclass(frozen=True)
class Example:
    mode: str

    def __post_init__(self):
        require(self.mode in (EQUALITY, PLAIN, INDEX), "unknown compaction scenario")

    @property
    def name(self):
        return "compact-" + self.mode

    @property
    def fields(self):
        return RANGE.fields() if self.mode == INDEX else q.FIELDS

    def keys(self, inputs):
        first, _, _ = q.fixtures(inputs)
        if self.mode == INDEX:
            return [first]
        extra = q.vault.decoded(inputs[0]["examples"]["key"])
        require(extra["_id"] == q.SECOND, "expected second public key")
        return [first, extra]

    def submitted(self, inputs):
        command = {COMMAND: q.COLL}
        if self.mode != PLAIN:
            command["compactionTokens"] = tokens(inputs)[self.mode]
            if self.mode == INDEX:
                command["encryptionInformation"] = q.schema(self.fields)
        return command

    def compact(self, inputs):
        command = {COMMAND: q.COLL}
        api = "mongoc_database_command_simple"
        sent = q.event(self.submitted(inputs))
        if self.mode != INDEX:
            absent = ("encryptionInformation",) + (("compactionTokens",) if self.mode == PLAIN else ())
            sent["command"] = replace(sent["command"], absent=absent)
        if self.mode == PLAIN:
            step = q.call(REJECT, api, command=command, database=q.DB, plain=True, events=[sent])
            issue = Contains({"domain": "server", "code": 40414, "message": TextIncludes((MISSING,))})
            reply = Contains({**fail(40414).fields, "errmsg": TextIncludes((MISSING,))})
            return replace(step, expect=Contains({"events": step.expect.fields["events"], "success": False,
                                                  "error": issue, "reply": reply}))
        events = []
        if self.mode == EQUALITY:
            events.append(q.event({"listCollections": 1, "filter": {"name": q.COLL}}))
        events.extend([q.vault_metadata(), q.lookup([k["_id"] for k in self.keys(inputs)]), sent])
        return succeeded(q.call(COMPACT, api, database=q.DB, command=command, events=events, result={"reply": ok()}))

    def program(self, inputs):
        _, master, _ = q.fixtures(inputs)
        steps = [q.plain(), *q.seed(self.keys(inputs)), q.create(self.fields)]
        if self.mode != PLAIN:
            steps.extend(q.configure(master))
        if self.mode == INDEX:
            encrypt, insert = x.write(RANGE, 0, initial=True)
            steps.extend([*x.configure(master), *x.options(RANGE), encrypt, succeeded(insert),
                          x.explicit("encrypt_opts_destroy"), x.explicit("destroy")])
        steps.append(self.compact(inputs))
        if self.mode == INDEX:
            steps.append(replace(q.find({"_id": 0}, [Contains(RANGE.doc(0))]), rules=(AFTER,)))
            stored = crud.stored(RANGE, {0: 0}, crud.fixture(inputs, RANGE))
        else:
            stored = q.find({}, [], plain=True)
        steps.append(replace(stored, rules=(AFTER,)))
        return q.finish(self.name, steps)


def histories(inputs):
    return [Example(mode).program(inputs) for mode in (EQUALITY, PLAIN, INDEX)]
