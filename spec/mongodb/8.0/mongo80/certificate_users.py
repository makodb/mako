"""One public test subject on an isolated TLS deployment, registered by its own administrator."""

from dataclasses import dataclass, replace

from . import replica, selection_logs
from .client import Call, ClientHistory
from .logout import anonymous
from .secure import Access, OPEN
from .terms import Contains, Elements, History, Kind, Long, Step, fail, ok, require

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


def privileges():
    identity = authenticated().fields["authInfo"].fields
    # The subject has just the local read role. In particular, no
    # cluster-wide privilege may stand in for its database-wide find.
    excluded = ("anyResource", "cluster", "system_buckets")
    resource = Contains({"db": DATABASE, "collection": Kind.STRING}, excluded)
    entry = Contains({"resource": resource, "actions": Elements(Kind.NONEMPTY, minimum=1)})
    read = Contains({"resource": Contains({"db": DATABASE, "collection": ""}, excluded),
                     "actions": Elements(Kind.NONEMPTY, some="find")})
    grants = Elements(entry, minimum=1, some=read)
    return ok(authInfo=Contains({**identity, "authenticatedUserPrivileges": grants}))


def speculative(named):
    handshake = {"hello": 1, "speculativeAuthenticate": login(named)}
    complete = Contains({"dbname": EXTERNAL, "user": SUBJECT}, ("ok",))
    hello = step("x509.speculative", "admin", handshake,
                 ok(isWritablePrimary=True, speculativeAuthenticate=complete))
    inspect = step("x509.grants", "admin", {**STATUS, "showPrivileges": True}, privileges())
    steps = (hello, inspect, step("x509.read", DATABASE, READ, empty()),
             step("x509.identity", EXTERNAL, {"logout": 1}, ok()),
             step("x509.identity", "admin", STATUS, anonymous()), step("x509.read", DATABASE, READ, fail(13)))
    return History("x509_speculative_" + ("named" if named else "inferred"), steps, replica.X509)


def versioned():
    from . import concern_options, stable
    before = step("x509.identity", "admin", STATUS, anonymous())
    control = step("x509.login", EXTERNAL, login(True), ok(dbname=EXTERNAL, user=SUBJECT))
    rejected = concern_options.unsupported(control.request, {"w": 1}, "wc.unsupported")
    versioned = replace(control, rules=(*control.rules, "api.v1"), request={**control.request, **stable.STRICT})
    signed_in = step("x509.identity", "admin", STATUS, authenticated())
    logout = step("x509.identity", EXTERNAL, {"logout": 1}, ok())
    return History("x509_versioned", (before, rejected, before, control, signed_in, logout, before,
                                      versioned, signed_in, logout, before), replica.X509)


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
    yield speculative(False)
    yield speculative(True)
    yield versioned()
    denied = step("x509.absent", EXTERNAL, login(), fail())
    yield History(WITHOUT_LEAF, (before, denied, before), replica.X509)


def application():
    a = Access()
    a.send("client.x509_access", "admin", STATUS, authenticated())
    a.send("client.x509_access", DATABASE, READ, empty())
    a.send("client.x509_access", DATABASE, WRITE, fail(13), allowed=False)
    a.send("client.x509_access", DATABASE, READ, empty())
    return tuple(a.calls)


def credentials(named):
    require(type(named) is bool, "explicit or inferred certificate identity")
    return {"authSource": EXTERNAL, "authMechanism": MECHANISM, **({"username": SUBJECT} if named else {})}


def single(api, rule, **options):
    return Call((rule,), None, {"api": api, **options}, Contains({"success": True, "events": []}, ("error",)))


def clients():
    yield registration()
    for named in (False, True):
        title = "driver-x509_named" if named else "driver-x509_inferred"
        opened = single(OPEN, "client.x509_open", **credentials(named))
        yield ClientHistory(title, (opened, *application()), profile=replica.X509)


@dataclass(frozen=True)
class Settings(ClientHistory):
    pooled: bool = False


def configured(named, method):
    """Start with unrelated trust and no leaf in the URI. Set both before use."""
    require(method in ("single", "pop", "try_pop"), "private client or pool checkout")
    title = "driver-x509_" + method + ("_named" if named else "_inferred")
    if method == "single":
        return Settings(title, (single(OPEN, "client.x509_open", **credentials(named)),
                                single("mongoc_client_set_ssl_opts", "client.x509_options"),
                                *application()), profile=replica.X509)

    def pool(action, **options):
        return selection_logs.local(action, "client.x509_pool", **options)

    def monitored(step):
        fields = step.expect.fields
        event, = fields["events"]
        events = [{**event, "operationId": Kind.INT64}]
        return replace(step, expect=replace(step.expect, fields={**fields, "events": events, "logs": []}))

    steps = (pool("new", **credentials(named)), pool("set_apm_callbacks"), pool("set_ssl_opts"),
             pool(method), *map(monitored, application()), pool("push"), pool("destroy"))
    return Settings(title, steps, profile=replica.X509, pooled=True)


def settings():
    return tuple(configured(named, method) for named in (False, True) for method in ("single", "pop", "try_pop"))


def all_clients():
    return (*clients(), *settings())
