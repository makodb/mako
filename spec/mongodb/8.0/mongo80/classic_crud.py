"""State transitions for the classic encrypted-string CRUD examples.

Plaintext state is independent of provider. Encode each deterministic
value with the explicit library handle or the published provider vector
only at the client boundary. Keep plaintext writes under bypass intact.
"""

from dataclasses import dataclass

from . import classic as c
from .terms import require


AGG = "aggregate"
BASIC = "basic"
BULK = "bulk"
BYPASS = "bypassAutoEncryption"
COMMAND = "bypassedCommand"
COUNT = "count"
DELETE = "delete"
DISTINCT = "distinct"
EXPLAIN = "explain"
FIND = "find"
REMOVE = "findOneAndDelete"
CHANGE = "findOneAndReplace"
MODIFY = "findOneAndUpdate"
MORE = "getMore"
INSERT = "insert"
ALIAS = "keyAltName"
MISSING = "missingKey"
REPLACE = "replaceOne"
MANY = "updateMany"
UPDATE = "updateOne"
FIELD = c.FIELD
ALTERNATE = "encrypted_w_altname"
EQUIVALENT = FIELD + "_equivalent"
RANDOM_ERROR = "Cannot query on fields encrypted with the randomized encryption"
MODIFYING = (REMOVE, CHANGE, MODIFY)
REWRITE = (REPLACE, MANY, UPDATE)
SEEDS = {AGG: (0,), BYPASS: (0,), COUNT: (0, 0), DELETE: (0, 1), DISTINCT: (0, 0, 1),
         EXPLAIN: (0, 1), FIND: (0, 1), REMOVE: (0, 1), CHANGE: (0,), MODIFY: (0,), MORE: (0, 1, 2),
         REPLACE: (0,), MANY: (0, 1), UPDATE: (0,)}
FILES = (AGG, BASIC, BULK, BYPASS, COMMAND, COUNT, DELETE, DISTINCT, EXPLAIN, FIND, *MODIFYING,
         MORE, INSERT, ALIAS, MISSING, *REWRITE)
SIZES = {AGG: 4, BASIC: 2, BYPASS: 2, COMMAND: 2, COUNT: 2, DELETE: 2, DISTINCT: 2, FIND: 3, INSERT: 2,
         ALIAS: 2, MANY: 2, UPDATE: 6}


def cases():
    for file in FILES:
        for index in range(3 if file == AGG else 0, SIZES.get(file, 1)):
            yield Case(file, index)


def row(uid, n, **extra):
    return {"_id": uid, FIELD: "string" + str(n), **extra}


def encode(doc, values, random):
    def value(name, original):
        if name in (FIELD, EQUIVALENT):
            return values[("string0", "string1", "string2").index(original)]
        if name in ("random", ALTERNATE):
            return random
        return original
    return {key: value(key, term) for key, term in doc.items()}


@dataclass(frozen=True)
class Case:
    file: str
    index: int = 0

    def __post_init__(self):
        require(self.file in FILES and type(self.index) is int
                and (self.index == 3 if self.file == AGG else 0 <= self.index < SIZES.get(self.file, 1)),
                "classic example outside pinned source")

    @property
    def label(self):
        return "classic-" + self.file.lower() + "-" + str(self.index)

    @property
    def random_query(self):
        return (self.file == FIND and self.index == 2 or self.file in (COUNT, DISTINCT, MANY, UPDATE)
                and self.index == 1)

    @property
    def rejected(self):
        return (self.random_query or self.file in (AGG, MISSING)
                or self.file in (COMMAND, ALIAS) and self.index == 1 or self.file == UPDATE and self.index >= 4)

    @property
    def in_query(self):
        return self.file in (FIND, DELETE) and self.index == 1 or self.file == MANY and not self.index

    def before(self):
        docs = [row(i, n) for i, n in enumerate(SEEDS.get(self.file, ()), 1)]
        if self.file == FIND:
            docs[1]["random"] = "abc"
        return docs

    def query(self):
        if self.random_query:
            return {"random": "abc"}
        if self.in_query:
            return {FIELD: {"$in": ["string0", "string1"]}}
        if self.file == UPDATE and self.index >= 2:
            return {}
        if self.file == MORE:
            return {}
        return {FIELD: "string1" if self.file == EXPLAIN else "string0"}

    def encrypted_query(self, values):
        query = self.query()
        require(not self.random_query, "no encrypted predicate for randomized field")
        if not query:
            return {}
        if self.in_query:
            return {FIELD: {"$in": values[:2]}}
        return {FIELD: {"$eq": values[1 if self.file == EXPLAIN else 0]}}

    def insertions(self):
        if self.file == BYPASS:
            return [row(2, 0)]
        if self.file == BASIC:
            return [{"_id": 1, "random": "123"}] if self.index else [row(1, 0)]
        if self.file == ALIAS:
            return [{"_id": 1, ALTERNATE: "string0", "altname": "altname"}]
        require(self.file in (INSERT, BULK, MISSING), "unknown insertion")
        docs = [row(1, 0, random="abc")]
        if self.file == BULK or self.index == 1:
            docs.append(row(2, 1))
        return docs

    def change(self):
        if self.file == UPDATE:
            if self.index == 2:
                return {"$unset": {FIELD: ""}}
            if self.index in (3, 4):
                return {"$rename": {FIELD: EQUIVALENT if self.index == 3 else "random"}}
            if self.index == 5:
                return {FIELD: "random"}
        if self.file == ALIAS:
            return {"$set": {ALTERNATE: "string0"}}
        changes = {FIELD: "string2" if self.file == MANY and not self.index else "string1"}
        if self.file in REWRITE and not self.random_query:
            changes["random"] = "abc"
        return changes if self.file in (CHANGE, REPLACE) else {"$set": changes}

    def encrypted_change(self, values, random):
        change = self.change()
        if "$set" in change:
            return {"$set": encode(change["$set"], values, random)}
        if self.file in (REPLACE, CHANGE):
            return encode(change, values, random)
        return change

    def matched(self):
        require(not self.random_query, "automatic query rejected before execution")
        query = self.query()
        if not query:
            return self.before()
        values = query[FIELD]["$in"] if self.in_query else [query[FIELD]]
        return [record for record in self.before() if record[FIELD] in values]

    def after(self):
        if self.rejected:
            return self.before()
        if self.file in (BYPASS, BASIC, INSERT, ALIAS):
            return [*self.before(), *self.insertions()]
        if self.file == BULK:
            first, _ = self.insertions()
            return [{**first, **self.change()["$set"]}]
        if self.file not in (*REWRITE, *MODIFYING, DELETE):
            return self.before()
        hits = self.matched()
        docs = []
        for record in self.before():
            if record not in hits:
                docs.append(record)
                continue
            if self.file in (DELETE, REMOVE):
                continue
            patch = self.change()
            if self.file in (REPLACE, CHANGE):
                record = {"_id": record["_id"], **patch}
            elif "$set" in patch:
                record.update(patch["$set"])
            elif "$rename" in patch:
                record[patch["$rename"][FIELD]] = record.pop(FIELD)
            else:
                del record[FIELD]
            docs.append(record)
        return docs

    def raw(self, values, random, *, initial=False):
        docs = self.before() if initial else self.after()
        return [doc if self.file == BYPASS and doc["_id"] == 2 else encode(doc, values, random) for doc in docs]
