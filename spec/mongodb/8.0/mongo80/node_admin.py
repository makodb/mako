"""An 8.0 server with no upgrade in progress and no remote application peers."""

from dataclasses import replace

from . import replica, stable_client
from .client import ClientHistory, simple_commands
from .locks import admin
from .secure import Access, SHA256
from .terms import Contains, FreshPassword, History, Kind, Number, fail, ok


FCV = "setFeatureCompatibilityVersion"
DROP = "dropConnections"
VERSION = "8.0"


def version():
    return admin("admin.version", {"getParameter": 1, "featureCompatibilityVersion": 1},
                 ok(featureCompatibilityVersion=Contains({"version": VERSION})))


def confirm():
    return admin("admin.fcv", {FCV: VERSION, "confirm": True}, ok())


def connections(*, member=False):
    hosts = ["localhost"]
    if member:
        hosts.append(replica.MEMBER)
    return admin("admin.outgoing", {DROP: 1, "hostAndPort": hosts, "comment": {"local": True}}, ok())


def wrong_database(step):
    denied = admin("admin.scope", step.request, fail())
    return replace(denied, request={**denied.request, "$db": "application"})


def versions(profile):
    verified = confirm()
    bounded = replace(verified, request={**verified.request, "writeConcern": {"wtimeout": 5000}})
    steps = [version(), wrong_database(verified), version(), verified, version(), bounded, version()]
    return History("admin_version_" + profile, tuple(steps), profile)


def missing_confirm(explicit):
    request = {FCV: VERSION}
    if explicit:
        request["confirm"] = False
    refused = Contains({"ok": Number(0), "errmsg": Kind.NONEMPTY})
    rejected = admin("admin.confirm", request, refused)
    return History("admin_confirm_" + ("false" if explicit else "missing"), (version(), rejected, version()))


def outgoing(profile):
    attempt = connections(member=profile == "replica")
    invalid = replace(admin("admin.hosts", {DROP: 1, "hostAndPort": "localhost"}, fail()),
                      invalid_type="hostAndPort")
    steps = [wrong_database(attempt), version(), invalid, version(), attempt, version()]
    return History("admin_connections_" + profile, tuple(steps), profile)


def histories():
    for profile in ("standalone", "replica"):
        yield versions(profile)
        yield outgoing(profile)
    for explicit in (False, True):
        yield missing_confirm(explicit)


def permissions():
    a = Access()
    a.bootstrap()
    commands = (("versions", confirm()), ("outgoing", connections()))
    for role, step in commands:
        grants = [{"resource": {"cluster": True}, "actions": ["getParameter", step.command]}]
        a.send("client.admin_roles", "admin", {"createRole": role, "roles": [], "privileges": grants}, ok())
        a.send("client.admin_roles", "admin", {"createUser": role, "pwd": FreshPassword(),
               "mechanisms": [SHA256], "roles": [role]}, ok())
    for principal, _ in commands:
        a.login("admin", principal)
        identity = {"authenticatedUsers": [{"user": principal, "db": "admin"}],
                    "authenticatedUserRoles": [{"role": principal, "db": "admin"}]}
        a.send("client.secure_identity", "admin", {"connectionStatus": 1}, ok(authInfo=Contains(identity)))
        for role, step in ((principal, version()), *commands, (principal, version())):
            cmd = dict(step.request)
            db = cmd.pop("$db")
            allowed = role == principal
            a.send("client.admin_access", db, cmd, step.expect if allowed else fail(13), allowed=allowed)
    return ClientHistory("driver-admin_permissions", tuple(a.calls), profile="secure")


def clients():
    local = simple_commands("admin_version", "client.admin_local",
                            (version(), confirm(), version(), connections(), version()))
    yield from stable_client.ordinary([local])
    yield permissions()
