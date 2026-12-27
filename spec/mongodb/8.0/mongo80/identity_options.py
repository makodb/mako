"""Projection of account mechanisms, denied foreign sessions and transaction comments."""

from dataclasses import replace

from .client import ClientHistory
from .locks import admin
from .secure import ADMIN, SHA256, Access, handshake
from .terms import FreshPassword, History, fail, ok
from .transactions import Transactions, read

ROLE = "userAdminAnyDatabase"
MECHS = "saslSupportedMechs"


def hello(include):
    step, = handshake().steps
    command = {"hello": 1, "comment": {"lookup": include}}
    if include:
        command[MECHS] = "admin." + ADMIN
        expected = replace(step.expect, fields={**step.expect.fields, MECHS: [SHA256]})
    else:
        expected = replace(step.expect, absent=(*step.expect.absent, MECHS))
    return replace(step, rules=(*step.rules, "hello.mechanisms"),
                   request={**command, "$db": "admin"}, expect=expected)


def secure():
    seed = {"createUser": ADMIN, "mechanisms": [SHA256], "roles": [ROLE], "pwd": FreshPassword()}
    steps = [handshake().steps[0], admin("hello.setup", seed, ok()), hello(True), hello(False)]
    owner = {"user": ADMIN, "db": "admin"}
    role = {"role": ROLE, "db": "admin"}
    for cmd in ({"killAllSessions": [owner]}, {"killAllSessionsByPattern": [{"users": [owner]}]},
                {"killAllSessionsByPattern": [{"roles": [role]}]}):
        steps.append(admin("session.other_owner", cmd, fail(13)))
        steps.append(hello(True))
    return History("account_hello", tuple(steps), "secure")


def client():
    access = Access()
    access.bootstrap()
    for include in (False, True, False):
        step = hello(include)
        command = dict(step.request)
        database = command.pop("$db")
        access.send("client.hello_mechanisms", database, command, step.expect)
    return ClientHistory("driver-account_hello", tuple(access.calls), "secure")


def transactions():
    m = Transactions("completion_comments")
    c = m.name
    m.issue({"insert": c, "documents": [{"_id": 1}]})
    s = m.session()
    for identity, commit in ((2, False), (3, True)):
        m.begin(s, "snapshot")
        m.issue({"insert": c, "documents": [{"_id": identity}]}, s)
        m.issue(read(c), s)
        m.end(s, commit, comment={"publish": commit, "operation": identity})
        m.issue(read(c))
    return m.finish()
