"""Collection helper behavior with a local encryptedFieldsMap and no key use."""

from dataclasses import dataclass, replace

from . import queryable as q
from .terms import Bag, Binary, Contains, TextIncludes, require


COLL = "encryptedCollection"
PLAIN = "plaintextCollection"
FIELDS = {"fields": [{"path": "firstName", "bsonType": "string", "keyId": Binary(bytes(16), 4)}]}
INVALID = {"escCollection": "invalid_esc_name", "ecocCollection": "invalid_ecoc_name", **FIELDS}
MESSAGE = "Encrypted State Collection name should follow"
MAPS = ({q.DB + "." + COLL: FIELDS}, {q.DB + "." + COLL: INVALID}, {})
DROPS = "client.qe_mapped_drop"
CREATE = "client.qe_mapped_create"
OBSERVE = "client.qe_observe_catalog"
CONFIG = "client.qe_map_settings"
CLUSTER = {"key": {"_id": 1}, "unique": True}


@dataclass(frozen=True)
class Case:
    i: int

    def __post_init__(self):
        require(type(self.i) is int and 0 <= self.i < 10, "unknown collection helper case")

    @property
    def owner(self):
        if self.i == 9:
            return 1
        return 2 if self.i in (5, 7, 8) else 0

    @property
    def collection(self):
        return PLAIN if self.i == 3 else COLL

    @property
    def fields(self):
        if self.owner == 2:
            return FIELDS
        return MAPS[self.owner].get(q.DB + "." + self.collection)

    @property
    def states(self):
        if not self.fields:
            return ()
        return tuple(self.fields.get(k, v) for k, v in q.state(self.collection).items())

    def options(self, final=False):
        if self.owner == 2 and not (final and self.i == 8):
            return {"encryptedFields": self.fields}
        return {}

    def lookup(self):
        return q.event({"listCollections": 1, "filter": {"name": self.collection}})

    def drop(self, *, final=False):
        commands = []
        if self.i == 3 or final and self.i == 8:
            commands.append(self.lookup())
        for name in (*self.states, self.collection):
            commands.append({"name": "drop", "database": q.DB,
                             "command": Contains({"drop": name}, ("encryptedFields",))})
        return q.call(DROPS, "mongoc_collection_drop_with_opts", database=q.DB, collection=self.collection,
                      opts=self.options(final), events=commands)

    def create(self):
        commands = [q.event({"create": name, "clusteredIndex": CLUSTER}) for name in self.states]
        data = {"create": self.collection}
        if self.fields:
            data["encryptedFields"] = self.fields
        commands.append(q.event(data))
        if self.owner == 2:
            commands.append(self.lookup())
        if self.fields and self.i != 9:
            commands.append(q.event({"createIndexes": self.collection, "indexes": [q.INDEX]}))
        call = q.call(CREATE, "mongoc_database_create_collection", database=q.DB, collection=self.collection,
                      opts=self.options(), events=commands, result={"name": self.collection})
        if self.i == 9:
            error = Contains({"domain": "server", "message": TextIncludes((MESSAGE,))})
            return replace(call, expect=Contains({"success": False, "events": commands, "error": error}, ("name",)))
        return call

    def inspect(self, *, dropped=False):
        rows = []
        if not dropped:
            rows.extend(Contains({"name": name, "type": "collection",
                                  "options": Contains({"clusteredIndex": Contains(CLUSTER)})}) for name in self.states)
            if self.i != 9:
                rows.append(Contains({"name": self.collection, "type": "collection"}))
        yield q.call(OBSERVE, "mongoc_database_find_collections_with_opts", database=q.DB, collection=self.collection,
                     plain=True, events=[q.event({"listCollections": 1})], result={"rows": Bag(rows)})
        if self.fields and self.i != 9 and (not dropped or self.i == 2):
            indexes = [] if dropped else [Contains({"name": "_id_", "key": {"_id": 1}}), Contains(q.INDEX)]
            yield q.call(OBSERVE, "mongoc_collection_find_indexes_with_opts", database=q.DB,
                         collection=self.collection, plain=True,
                         events=[q.event({"listIndexes": self.collection, "cursor": {}})], result={"rows": Bag(indexes)})

    def program(self, inputs):
        _, master, _ = q.fixtures(inputs)
        settings = [replace(s, rules=(CONFIG,)) for s in q.configure(master, MAPS[self.owner])]
        steps = [q.plain(), *settings, self.drop(), *self.inspect(dropped=True)]
        if self.i != 6:
            steps.extend([self.create(), *self.inspect()])
        if self.i in (2, 7, 8):
            steps.extend([self.drop(final=True), *self.inspect(dropped=True)])
        return q.finish("catalog-" + str(self.i), steps)


def histories(inputs):
    return [Case(i).program(inputs) for i in range(10)]
