"""The public command directory and access before authenticating a client."""

from dataclasses import replace

from . import diagnostics, identity_options, replica, routing, secure
from .client import ClientHistory, simple_commands
from .locks import admin
from .terms import Contains, Elements, History, Kind, SortedCommands, fail, ok, require

SUITE = "command-directory"
SECURED = ("secure", replica.SECURE, replica.SECURE_ROUTER)
REMOVED = ("getLastError", "shardConnPoolStats", "unsetSharding")


def directory():
    greeting = Contains({"help": Kind.STRING, "secondaryOk": Kind.BOOLEAN, "adminOnly": Kind.BOOLEAN,
                         "requiresAuth": False})
    fields = {"hello": greeting, "isMaster": greeting, "ping": Kind.DOCUMENT,
              "insert": Contains({"requiresAuth": True}),
              "find": Contains({"apiVersions": ["1"], "deprecatedApiVersions": []}),
              "serverStatus": Contains({"apiVersions": [], "deprecatedApiVersions": []}),
              "listCommands": Contains({"requiresAuth": False})}
    names = Contains(fields, (*REMOVED, "configureFailPoint"))
    return admin("directory.sorted", {"listCommands": 1}, ok(commands=SortedCommands(names)))


def unprotected(profile):
    require(profile in ("standalone", "replica", replica.ROUTER), "directory host")
    step = directory()
    other = replace(step, request={"listCommands": 1, "$db": "directory_probe"})
    return History("directory_" + profile, (step, other), profile)


def bootstrap():
    """Initiate only the protected config member before opening the private router."""
    first, primary = routing.bootstrap().steps[:2]
    return History(replica.SETUPS[replica.SECURE_ROUTER], (
        replace(first, rules=(*first.rules, "wire.secure_init")),
        replace(primary, rules=(*primary.rules, "wire.secure_init", "wire.tls"))), replica.SECURE_ROUTER)


def anonymous(profile="secure"):
    require(profile in SECURED, "private directory host")
    hello, seed = identity_options.secure().steps[:2]
    if profile == replica.SECURE_ROUTER:
        hello = routing.hello()
        hello = replace(hello, rules=(*hello.rules, "wire.tls"))
    databases = {"listDatabases": 1}
    first = admin("directory.local", databases, ok(databases=Elements(Kind.DOCUMENT)))
    denied = admin("directory.disabled", databases, fail(13))
    identity = diagnostics.diagnostic({"connectionStatus": 1})
    catalog = directory()
    # Do not authenticate after creating the first user. The same connection
    # loses the localhost exception and still sees the public command list.
    name = "directory_anonymous" + ("_" + profile if profile != "secure" else "")
    return History(name, (hello, first, catalog, seed, identity, denied, catalog, denied), profile)


def histories():
    for profile in "standalone", "replica", replica.ROUTER:
        yield unprotected(profile)
    yield bootstrap()
    for profile in SECURED:
        yield anonymous(profile)


def anonymous_client(profile="secure"):
    p = anonymous(profile)
    c = secure.Access(replica=profile == replica.SECURE)
    for step in p.steps[1:]:
        body = dict(step.request)
        db = body.pop("$db")
        rule = "client.local_admin" if step.command == "createUser" else "client.directory_anonymous"
        c.send(rule, db, body, step.expect, allowed="directory.disabled" not in step.rules)
    return ClientHistory("driver-" + p.name, tuple(c.calls), profile)


def clients():
    for profile in "standalone", "replica", replica.ROUTER:
        p = unprotected(profile)
        if profile == "replica":
            c = secure.Access(replica=True)
            for step in p.steps:
                c.send("client.directory", step.request["$db"], {"listCommands": 1}, step.expect)
            yield ClientHistory("driver-" + p.name, tuple(c.calls), profile)
        else:
            yield replace(simple_commands(p.name, "client.directory", p.steps), profile=profile)
