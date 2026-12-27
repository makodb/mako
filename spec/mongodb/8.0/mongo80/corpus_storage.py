"""Insert canonical examples as embedded documents, preserving every BSON byte."""

from base64 import b64decode

from . import option_pairs, stable_client
from .client import simple_commands
from .terms import Binary, Contains, CorpusDocument, History, Kind, Long, Number, Step, ok, require


SUITE = "corpus-storage"
RAW = "binary.corpus_storage"
CLIENT = "client.corpus_storage"
NONCOLUMN = "1D000000057800100000000773FFD26444B34C6990E8E7D1DFC035D400"
COLUMN = Binary(b64decode("AQAAAAAAAAAAQJN/AAAAAAAAAAIAAAAAAAAABwAAAAAAAAAOAAAAAAAAAAA="), 7)
COLUMN_RULE = "binary.column_validation"
COLUMN_CLIENT = "client.column_validation"


def history(suite, rows, suffix):
    name = "corpus_" + suffix + "_" + suite.replace("-", "_")
    documents = [{"_id": r["index"], "specimen": CorpusDocument(bytes.fromhex(r["canonical_bson"]))} for r in rows]
    require(0 < len(documents) < 1000 and all(a["_id"] < b["_id"] for a, b in zip(documents, documents[1:])),
            "nonempty group in fixture order")
    rules = ("wire.body", "wire.frame", "wire.bson", RAW)
    insert = {"insert": name, "documents": documents, "ordered": False, "$db": "contract"}
    find = {"find": name, "filter": {}, "sort": {"_id": 1}, "batchSize": 1000, "$db": "contract"}
    cursor = Contains({"ns": "contract." + name, "id": Long(0), "firstBatch": documents})
    return History(name, (Step(rules, insert, ok(n=Number(len(documents), True))), Step(rules, find, ok(cursor=cursor))))


def column(row, suffix):
    name = "corpus_column_" + suffix
    require((row["suite"], row["index"], row["canonical_bson"]) == ("binary", 9, NONCOLUMN),
            "known subtype 7 fixture without a column terminator")
    bad = {"_id": 9, "specimen": CorpusDocument(bytes.fromhex(NONCOLUMN))}
    control = {"_id": 9, "x": COLUMN}
    rules = ("wire.body", "wire.frame", "wire.bson", COLUMN_RULE)
    find = {"find": name, "filter": {}, "$db": "contract"}
    insert = {"insert": name, "documents": [bad], "$db": "contract"}
    error = Contains({"ok": Number(0), "code": 378, "codeName": "NonConformantBSON", "errmsg": Kind.NONEMPTY},
                     ("writeErrors",))
    def read(docs):
        return Step(rules, find, ok(cursor=Contains({"ns": "contract." + name, "id": Long(0), "firstBatch": docs})))
    return History(name, (Step(rules, insert, error), read([]),
                          Step(rules, {**insert, "documents": [control]}, ok(n=Number(1, True))), read([control])))


def histories(rows):
    groups = {}
    invalid_columns = []
    for row in rows:
        if row["group"] == "valid":
            if row["suite"] == "binary" and row["index"] == 9:
                invalid_columns.append(row)
            else:
                groups.setdefault(row["suite"], []).append(row)
    raw = [history(k, v, "wire") for k, v in groups.items()]
    clients = [history(k, v, "driver") for k, v in groups.items()]
    commands = [simple_commands(p.name, CLIENT, p.steps) for p in clients]
    invalid, = invalid_columns
    raw.append(column(invalid, "wire"))
    commands.append(option_pairs.monitored(column(invalid, "driver"), COLUMN_CLIENT))
    return raw, list(stable_client.ordinary(commands))
