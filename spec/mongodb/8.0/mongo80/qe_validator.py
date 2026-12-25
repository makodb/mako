"""Create, collMod and partial indexes with classic and queryable schemas."""

from dataclasses import dataclass, replace

from . import qe_catalog as c, queryable as q
from .terms import Bag, Binary, Contains, ok, require


PLAIN = "create-and-createIndexes"
CLASSIC = "validatorAndPartialFieldExpression"
QUERYABLE = "fle2v2-" + CLASSIC
FILES = (PLAIN, CLASSIC, QUERYABLE)
VALID = "unencrypted_string"
MESSAGE = "Comparison to encrypted fields not supported"
CREATE = "client.qe_validator"
INDEX = "client.qe_partial"
VERIFY = "client.qe_predicate_state"
CONTROL = "client.qe_predicate_control"
NAMESPACE = q.DB + "." + c.COLL
CLASSIC_ID = Binary(bytes(16), 4)


def schema():
    def field(algorithm, by_name=False):
        return {"encrypt": {"keyId": "/altname" if by_name else [CLASSIC_ID], "bsonType": "string",
                            "algorithm": "AEAD_AES_256_CBC_HMAC_SHA_512-" + algorithm}}

    return {"properties": {"encrypted_w_altname": field("Random", True), "encrypted_string": field("Deterministic"),
                           "random": field("Random"), "encrypted_string_equivalent": field("Deterministic")},
            "bsonType": "object"}


@dataclass(frozen=True)
class Example:
    file: str
    index: int

    def __post_init__(self):
        require(self.file in FILES and type(self.index) is int and 0 <= self.index < (2 if self.file == PLAIN else 6),
                "unknown validator example")

    @property
    def label(self):
        family = {QUERYABLE: "queryable", CLASSIC: "classic", PLAIN: "plain"}
        return f"validator-{family[self.file]}-{self.index}"

    @property
    def coll(self):
        return "unencryptedCollection" if self.file == PLAIN else c.COLL

    @property
    def initial(self):
        return self.coll if self.file == PLAIN else q.COLL

    @property
    def mode(self):
        if self.file == PLAIN:
            return ("create", "createIndexes")[self.index]
        return ("create", "collMod", "createIndexes")[self.index // 2]

    @property
    def field(self):
        if self.file == PLAIN or self.index % 2 == 0:
            return VALID
        return q.INDEXED if self.file == QUERYABLE else "encrypted_string"

    @property
    def mapped(self):
        return self.file == QUERYABLE

    def rejected(self):
        if self.mapped:
            return any(item["path"] == self.field for item in q.FIELDS["fields"])
        return self.file == CLASSIC and self.field in schema()["properties"]

    def index_model(self):
        if self.file == PLAIN:
            return {"name": "name", "key": {"x": 1}}
        return {"name": "name", "key": {"name": 1}, "partialFilterExpression": {self.field: "foo"}}

    def command(self):
        cmd = {self.mode: self.coll}
        if self.mode == "createIndexes":
            cmd["indexes"] = [self.index_model()]
        else:
            cmd["validator"] = {self.field: "foo"}
        return cmd

    def options(self):
        if self.mapped:
            return {"encryptedFieldsMap": {NAMESPACE: q.FIELDS}}
        if self.file == CLASSIC:
            return {"schemaMap": {NAMESPACE: schema()}}
        return {}

    def creation(self):
        steps = [q.call(CREATE, "mongoc_database_create_collection", database=q.DB, collection=self.initial,
                        plain=True, events=[q.event({"create": self.initial})], result={"name": self.initial})]
        if self.mapped:
            steps.append(c.Case(0).drop())
            call = q.create(q.FIELDS, coll=self.coll, plain=False)
        else:
            steps.append(q.call(CREATE, "mongoc_collection_drop_with_opts", database=q.DB, collection=self.coll,
                                events=[q.event({"drop": self.coll})]))
            call = q.call(CREATE, "mongoc_database_create_collection", database=q.DB, collection=self.coll,
                          opts={}, events=[q.event({"create": self.coll})], result={"name": self.coll})
        # The application selects the configured field map. Pass only
        # the validator to the helper and check both fields on the wire.
        opts = {"validator": self.command()["validator"]} if self.mode == "create" else {}
        events = list(call.expect.fields["events"])
        event = q.event({"create": self.coll, **({"encryptedFields": q.FIELDS} if self.mapped else {}), **opts})
        events[2 if self.mapped else 0] = event
        steps.append(replace(call, rules=(CREATE,), request={**call.request, "opts": opts},
                             expect=Contains({"success": True, "events": events, "name": self.coll}, ("error",))))
        return steps

    def observe(self):
        rows = []
        if self.initial != self.coll:
            rows.append(Contains({"name": self.initial}))
        if self.mapped:
            rows.extend(Contains({"name": name}) for name in q.state(self.coll).values())
        opts = {"validator": self.command()["validator"]} if self.mode != "createIndexes" else {}
        rows.append(Contains({"name": self.coll, "options": Contains(opts)}))
        yield q.call(VERIFY, "mongoc_database_find_collections_with_opts", database=q.DB, collection=self.coll,
                     plain=True, events=[q.event({"listCollections": 1})], result={"rows": Bag(rows)})
        if self.mode == "createIndexes":
            indexes = [Contains({"key": {"_id": 1}, "name": "_id_"}), Contains(self.index_model())]
            if self.mapped:
                indexes.append(Contains(q.INDEX))
            yield q.call(VERIFY, "mongoc_collection_find_indexes_with_opts", database=q.DB, collection=self.coll,
                         plain=True, events=[q.event({"listIndexes": self.coll, "cursor": {}})],
                         result={"rows": Bag(indexes)})

    def program(self, inputs):
        require(not self.rejected(), "a rejected comparison needs automatic query analysis")
        return self._bypass(inputs, False)

    def server_control(self, inputs):
        """Record the server effect with the automatic comparison check absent."""
        require(self.rejected(), "a permitted predicate already has a separate program")
        return self._bypass(inputs, True)

    def _bypass(self, inputs, control):
        require(control == self.rejected(), "separate automatic and server obligations")
        _, master, _ = q.fixtures(inputs)
        opts = self.options()
        settings = [replace(s, rules=(CREATE,)) for s in q.configure(master, opts.get("encryptedFieldsMap"),
                                                                    schema_map=opts.get("schemaMap"))]
        steps = [q.plain(), *settings, *self.creation()]
        if self.mode != "create":
            command = self.command()
            args = {"database": q.DB, "events": [q.event(command)], "result": {"reply": ok()}}
            if self.file == PLAIN:
                model = {"keys": self.index_model()["key"], "options": {"name": "name"}}
                args["events"].insert(0, q.event({"listCollections": 1, "filter": {"name": self.coll}}))
                steps.append(q.call(INDEX, "mongoc_collection_create_indexes_with_opts", collection=self.coll,
                                    models=[model], **args))
            else:
                rule = INDEX if self.mode == "createIndexes" else CREATE
                steps.append(q.call(rule, "mongoc_database_command_simple", command=command, **args))
        steps.extend(self.observe())
        if control:
            # Do not count a comparison on an encrypted path toward
            # the permitted-predicate rules of the original programs.
            steps = [replace(s, rules=(CONTROL,)) if s.rules != (q.PLAIN,) else s for s in steps]
            return q.finish("control-" + self.label, steps)
        return q.finish(self.label, steps)


def examples(file):
    for i in range(2 if file == PLAIN else 6):
        yield Example(file, i)


def histories(inputs):
    return [e.program(inputs) for file in FILES for e in examples(file) if not e.rejected()]


def server_controls(inputs):
    return [e.server_control(inputs) for file in FILES for e in examples(file) if e.rejected()]
