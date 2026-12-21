"""Public declaration and access checks without data keys, payloads or an encryption service."""

from .client import ClientHistory
from .model import Model
from .secure import Access, handshake
from .terms import Binary, Contains, History, Kind, Number, Step, require

# A synthetic UUID identifies no key. No key vault or KMS is involved.
ID = Binary(bytes.fromhex("095183f1524b423c859ead73317fb58b"), 4)
COMPACT = "compactStructuredEncryptionData"
FIELD = {"path": "private", "bsonType": "string", "keyId": ID}
REJECTION = Contains({"ok": Number(0), "errmsg": Kind.NONEMPTY}, ("cursor",))
FRAME = ("wire.frame", "wire.body")


def missing(required):
    require(required in ("path", "keyId"), "specified omissions")
    return {"fields": [{k: v for k, v in FIELD.items() if k != required}]}


def declaration(required, *, driver=False):
    database = ("catalog_driver_missing_" if driver else "catalog_missing_") + required.lower()
    m = Model("field_without_" + required, "records", database)
    catalog = {"listCollections": 1, "filter": {"name": m.collection}, "nameOnly": True}
    m.issue(catalog)
    malformed = {"create": m.collection, "encryptedFields": missing(required), "$db": m.database}
    m.steps.append(Step((*FRAME, "metadata.declaration"), malformed, REJECTION))
    m.issue(catalog)
    m.issue({"create": m.collection})
    m.issue(catalog)
    return m.finish()


def requests(database, collection):
    yield database, {COMPACT: collection, "compactionTokens": {}}, "metadata.compact"
    namespace = database + "." + collection
    info = {"type": 1, "schema": {namespace: {"fields": [dict(FIELD)]}}}
    for options in ({}, {"encryptionInformation": info}):
        command = {"bulkWrite": 1, "ops": [{"insert": 0, "document": {"_id": 2}}],
                   "nsInfo": [{"ns": namespace, **options}]}
        yield "admin", command, "metadata.bulk"


def histories():
    for key in ("path", "keyId"):
        yield declaration(key)
    live, = handshake().steps
    steps = [live]
    for database, cmd, rule in requests("restricted", "reports"):
        steps.append(Step((*FRAME, rule), {**cmd, "$db": database}, REJECTION))
        steps.append(live)
    yield History("metadata_no_role", tuple(steps), "secure")


def declare():
    calls = Access()
    for step in declaration("keyId", driver=True).steps:
        command = dict(step.request)
        database = command.pop("$db")
        calls.send("client.declaration", database, command, step.expect,
                   allowed="metadata.declaration" not in step.rules)
    return ClientHistory("driver-field_missing_id", tuple(calls.calls))


def restricted():
    a = Access()
    users = a.accounts
    roles = users.roles
    a.bootstrap()
    for name, action in (("view", "find"), ("contribute", "insert")):
        a.administer(roles.write, "createRole", name, roles=[], privileges=[roles.resource("reports", action)])
    a.administer(users.create, "writer", roles=["contribute"])
    a.administer(users.create, "reader", roles=["view"])
    a.connect("writer")
    a.insert(1)
    a.connect("reader")
    a.read()
    require(a.grants == {("reports", "find")}, "ordinary read access only")
    for database, cmd, _ in requests(users.database, "reports"):
        a.send("client.metadata_access", database, cmd, REJECTION, allowed=False)
        a.read()
    return ClientHistory("driver-metadata_denied", tuple(a.calls), profile="secure")
