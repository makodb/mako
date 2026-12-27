"""One public test subject on an isolated TLS deployment, registered by its own administrator."""

from dataclasses import dataclass, replace

from . import replica, role_resources, selection_logs, status_options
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


SCOPE_SUITE = "x509-resources"
SCOPES = tuple(role_resources.RESOURCES)
REGISTRATIONS = {None: SETUP, **{scope: SETUP + "_" + scope for scope in SCOPES}}
SCOPED = {"x509_resource_" + scope: scope for scope in SCOPES}


def setup_name(name):
    if name in REGISTRATIONS.values():
        return name
    return REGISTRATIONS[SCOPED.get(name)]


def scoped_role(scope):
    require(scope in SCOPES, "reviewed resource")
    return {"role": "observer_" + scope, "db": "admin"}


def privilege(scope):
    return {"resource": dict(role_resources.RESOURCES[scope]),
            "actions": ["serverStatus" if scope == "cluster" else "find"]}


def registration(scope=None):
    a = Access()
    a.bootstrap()
    role = ROLE if scope is None else scoped_role(scope)
    if scope is not None:
        a.send("client.x509_role", "admin", {"createRole": role["role"], "roles": [],
                                             "privileges": [privilege(scope)]}, ok())
    a.send("client.x509_seed", EXTERNAL, {"createUser": SUBJECT, "roles": [role]}, ok())
    return ClientHistory(REGISTRATIONS[scope], tuple(a.calls), profile=replica.X509)


def registrations():
    return tuple(registration(scope) for scope in SCOPES)


def resource_matches(resource, db, collection):
    """The resource search list for a normal or system.buckets namespace."""
    if resource.get("anyResource") is True:
        return True
    prefix = "system.buckets."
    return ("system_buckets" in resource and collection.startswith(prefix)
            and resource.get("db", "") in ("", db)
            and resource["system_buckets"] in ("", collection[len(prefix):]))


def scoped_history(scope):
    # Each account lives in a fresh deployment. Reads address absent
    # collections, so permission and data contents are independent.
    grant = privilege(scope)
    resource = grant["resource"]
    identity = {"authenticatedUsers": [{"user": SUBJECT, "db": EXTERNAL}],
                "authenticatedUserRoles": [scoped_role(scope)]}
    simple = Contains(identity, ("authenticatedUserPrivileges",))
    full = {**identity, "authenticatedUserPrivileges": [role_resources.canonical(grant)]}
    before = step("x509.identity", "admin", STATUS, anonymous())
    visible = step("x509.scope", "admin", {**STATUS, "showPrivileges": True}, ok(authInfo=full))
    health = {"serverStatus": 1}
    steps = [before, step("x509.login", EXTERNAL, login(True), ok(dbname=EXTERNAL, user=SUBJECT)),
             step("x509.scope", "admin", STATUS, ok(authInfo=simple)), visible,
             step("x509.access", "admin", health, ok(**status_options.BASE) if scope == "cluster" else fail(13))]
    local = role_resources.LOCAL
    for db in (local, local + "_second"):
        for coll in ("readings", "system.buckets.readings", "system.buckets.other"):
            request = {"find": coll, "filter": {}}
            result = fail(13)
            if resource_matches(resource, db, coll):
                result = ok(cursor=Contains({"ns": db + "." + coll, "id": Long(0), "firstBatch": []}))
            steps.append(step("x509.access", db, request, result))
    steps.extend([step("x509.access", local, WRITE, fail(13)), visible,
                  step("x509.identity", EXTERNAL, {"logout": 1}, ok()), before])
    db, request = ("admin", health) if scope == "cluster" else (local, {"find": "system.buckets.readings"})
    steps.append(step("x509.access", db, request, fail(13)))
    return History("x509_resource_" + scope, tuple(steps), replica.X509)


def scoped_histories():
    return tuple(scoped_history(scope) for scope in SCOPES)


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


def field_types():
    """Type checks on one local connection with the registered certificate."""
    from .operator_trials import failure
    from .option_pairs import malformed
    before = step("x509.identity", "admin", STATUS, anonymous())
    control = step("x509.login", EXTERNAL, login(True), ok(dbname=EXTERNAL, user=SUBJECT))
    steps = [before]
    for key in ("mechanism", "user"):
        wrong = replace(control, rules=("wire.frame", "wire.body", "declaration.x509_string"),
                        request=malformed(control.request, key), expect=failure(None), invalid_type=key)
        steps.extend((wrong, before))
    steps.extend((control, step("x509.identity", "admin", STATUS, authenticated()),
                  step("x509.read", DATABASE, READ, empty()),
                  step("x509.identity", EXTERNAL, {"logout": 1}, ok()), before))
    return History("x509_field_types", tuple(steps), replica.X509)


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
    yield from strict_cases(driver=False)
    yield field_types()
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


def explicit_login(named):
    """Send an application command on a fresh TLS connection with only the registered leaf."""
    from . import operator_trials

    require(type(named) is bool, "explicit or inferred subject")
    plan = next(p for p in histories() if p.name == ("x509_named" if named else "x509_inferred"))
    steps = []
    for s in plan.steps:
        req, started = operator_trials.simple_command(s, plan.profile)
        rules = ("client.x509_command",)
        if s.command == "authenticate":
            # The event identifies the command but must hide the entire body.
            started = {**started, "command": {}}
        else:
            rules += ("client.monitor",)
        if s.expect == fail(13):
            expected = operator_trials.server_failure(operator_trials.failure(13), started)
        else:
            expected = Contains({"success": True, "events": [started], "reply": s.expect}, ("error",))
        steps.append(Call(rules, s.command, req, expected))
    return ClientHistory("driver-command_" + plan.name, tuple(steps), profile=plan.profile)


def strict_cases(*, driver):
    """Select Stable API v1 on a fresh connection to the registered test database."""
    from . import api_strict_fields as api, declared_hello, operator_trials, stable, stable_client

    for named in (False, True):
        label = "x509_strict_" + ("named" if named else "inferred")
        steps = [
            step("api.v1", "admin", {"hello": 1}, declared_hello.command({}, driver=False).expect),
            step("api.v1", EXTERNAL, login(named), ok(dbname=EXTERNAL, user=SUBJECT)),
            step("api.v1", DATABASE, READ, empty()),
            step("api.v1", "admin", {"hello": 1}, declared_hello.command({}, driver=False, repeat=True).expect),
        ]
        if not driver:
            strict = tuple(replace(s, rules=(*s.rules, "x509.strict"),
                                   request={**s.request, **stable.STRICT}) for s in steps)
            yield History(label, strict, replica.X509)
            continue
        calls = [stable_client.configure(api.CONFIG)]
        for s in steps:
            request, event = operator_trials.simple_command(s, replica.X509)
            sensitive = s.command == "authenticate"
            if sensitive:
                event = {**event, "command": {}}
            expected = Contains({"success": True, "events": [event], "reply": s.expect}, ("error",))
            call = Call(("client.x509_strict",), s.command, request, expected)
            calls.append(call if sensitive else stable_client.annotate(call, api.CONFIG))
        yield ClientHistory("driver-" + label, tuple(calls), profile=replica.X509)


def all_clients():
    return (*clients(), *settings(), explicit_login(False), explicit_login(True), *strict_cases(driver=True))
