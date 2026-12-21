"""One public test subject on an isolated TLS deployment, registered by its own administrator."""

from . import replica
from .client import Call, ClientHistory
from .logout import anonymous
from .secure import Access, OPEN
from .terms import Contains, History, Long, Step, fail, ok, require

SETUP = "driver-x509_register"
WITHOUT_LEAF = "x509_missing_certificate"
EXTERNAL = "$external"
SUBJECT = "CN=reader,O=ContractClients"
MECHANISM = "MONGODB-X509"
DATABASE = "certificate_reports"
COLL = "records"
ROLE = {"role": "read", "db": DATABASE}
STATUS = {"connectionStatus": 1}
READ = {"find": COLL, "filter": {}}
WRITE = {"insert": COLL, "documents": [{"_id": 1}]}


def registration():
    a = Access()
    a.bootstrap()
    a.send("client.x509_seed", EXTERNAL, {"createUser": SUBJECT, "roles": [ROLE]}, ok())
    return ClientHistory(SETUP, tuple(a.calls), profile=replica.X509)


def authenticated():
    identity = {"user": SUBJECT, "db": EXTERNAL}
    return ok(authInfo=Contains({"authenticatedUsers": [identity], "authenticatedUserRoles": [ROLE]},
                                ("authenticatedUserPrivileges",)))


def empty():
    return ok(cursor=Contains({"ns": DATABASE + "." + COLL, "id": Long(0), "firstBatch": []}))


def step(rule, database, cmd, expected):
    return Step(("wire.frame", "wire.body", rule), {**cmd, "$db": database}, expected)


def login(named=False):
    require(type(named) is bool, "explicit or inferred certificate identity")
    return {"authenticate": 1, "mechanism": MECHANISM, **({"user": SUBJECT} if named else {})}


def histories():
    before = step("x509.identity", "admin", STATUS, anonymous())
    read = step("x509.read", DATABASE, READ, empty())
    for named in (False, True):
        title = "x509_named" if named else "x509_inferred"
        steps = (before, step("x509.login", EXTERNAL, login(named), ok(dbname=EXTERNAL, user=SUBJECT)),
                 step("x509.identity", "admin", STATUS, authenticated()), read,
                 step("x509.read", DATABASE, WRITE, fail(13)), read,
                 step("x509.identity", EXTERNAL, {"logout": 1}, ok()), before,
                 step("x509.read", DATABASE, READ, fail(13)))
        yield History(title, steps, replica.X509)
    denied = step("x509.absent", EXTERNAL, login(), fail())
    yield History(WITHOUT_LEAF, (before, denied, before), replica.X509)


def clients():
    yield registration()
    for named in (False, True):
        title = "driver-x509_named" if named else "driver-x509_inferred"
        a = Access()
        req = {"api": OPEN, "authSource": EXTERNAL, "authMechanism": MECHANISM}
        if named:
            req["username"] = SUBJECT
        a.record(Call(("client.x509_open",), None, req, Contains({"success": True, "events": []}, ("error",))))
        a.send("client.x509_access", "admin", STATUS, authenticated())
        a.send("client.x509_access", DATABASE, READ, empty())
        a.send("client.x509_access", DATABASE, WRITE, fail(13), allowed=False)
        a.send("client.x509_access", DATABASE, READ, empty())
        yield ClientHistory(title, tuple(a.calls), profile=replica.X509)
