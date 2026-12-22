"""Single-threaded C clients, server selection and session generation."""

from dataclasses import replace

from . import descriptions, replica
from .client import Call, ClientHistory
from .session_client import SessionClient
from .terms import Bind, Contains, Kind, Ref, TextIncludes, ok, require


SUITE = "client-lifetime"
PING = "client.command_options"
RESET = "client.reset_sessions"
STALE = "client.stale_session"
DESTROY = "client.close_sessions"
SELECT = "client.selected_ping"
COMMAND = "mongoc_client_command_with_opts"
TARGET = "mongoc_client_command_simple_with_server_id"
APIS = (COMMAND, "mongoc_client_destroy", "mongoc_client_reset")
MODES = ("release", "clear", "invalidate")


def selected(profile):
    require(profile in descriptions.PROFILES, "one selectable member")
    steps = descriptions.select_id(write=False)
    request = {"api": TARGET, "database": "admin", "command": {"ping": 1}, "observeSelected": True}
    event = {"name": "ping", "database": "admin", "command": Contains({"ping": 1}),
             "server": descriptions.IDENTITY}
    result = Contains({"success": True, "events": [event], "reply": ok()}, ("error",))
    steps.append(Call((SELECT, "client.monitor"), "ping", request, result))
    return ClientHistory("driver-selected-ping-" + profile, tuple(steps), profile)


def ping(client, *, implicit=False, stale=False):
    require(client.active and not (implicit and stale), "a known session handle")
    args = {"database": "admin", "command": {"ping": 1}}
    if not implicit:
        args["useSession"] = True
    if stale:
        error = Contains({"domain": "command", "invalidArgument": True, "message": TextIncludes(("Invalid sessionId",))})
        client.method("command_with_opts", STALE, args, command="ping", success=False, error=error)
        return None
    current = Bind("afterReset", Kind.UUID4, fresh=True) if implicit else client.active
    body = Contains({"ping": 1, "lsid": {"id": current}}, ("txnNumber", "sessionId"))
    event = {"name": "ping", "database": "admin", "command": body}
    client.method("command_with_opts", PING, args, command="ping", events=[event], reply=ok())
    return Ref(current.name, Kind.UUID4)


def session(mode, profile):
    require(mode in MODES and profile in ("replica", replica.ROUTER), "client lifetime profile")
    c = SessionClient("client_" + mode + "_" + profile)
    c.start()
    original = ping(c)
    if mode != "invalidate":
        c.end()
    if mode != "release":
        c.method("reset", RESET)
    ending = original if mode == "release" else None
    if mode == "invalidate":
        # Keep the stale handle owned by the caller while the client
        # starts a new implicit session. Destroy the stale handle last.
        ending = ping(c, implicit=True)
        ping(c, stale=True)
        c.method("session_destroy", RESET)
        c.active = None
    events = []
    if ending:
        command = Contains({"endSessions": [{"id": ending}]}, ("lsid", "txnNumber"))
        events = [{"name": "endSessions", "database": "admin", "command": command}]
    # A void destructor may issue a best-effort cleanup command. Its
    # return proves only local completion, never server acknowledgment.
    c.calls.append(Call((DESTROY,), "endSessions" if ending else None, {"api": "mongoc_client_destroy"},
                        Contains({"success": True, "events": events}, ("error", "reply"))))
    return replace(c.finish(), profile=profile)


def histories():
    return ([session(mode, profile) for profile in ("replica", replica.ROUTER) for mode in MODES]
            + [selected(profile) for profile in descriptions.PROFILES])
