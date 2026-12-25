"""Explicit and implicit watch lifetimes and deferred creation errors."""

from dataclasses import replace

from . import session_catalog, session_methods, stable_client
from .client import Call
from .session_client import SessionClient
from .stream_client import WatchClient
from .terms import Contains, Ref, require, same_pattern


SUITE = "session-watch"
PREFIX = "driver-stream_session_watch_"
PAIR = "client.session_watch_pair"
INVALID = "client.session_watch_invalid"
SCOPES = ("collection", "database", "client")


class Watch(WatchClient, SessionClient):
    def observe(self, scope, explicit):
        suffix = "First" if explicit else "Second"
        self.lsid = self.active if explicit else Ref("implicitReader")
        self.cursor = Ref("watchCursor" + suffix)
        at = len(self.calls)
        self.watch(scope=scope, namespace_binding="watchNamespace" + suffix)
        call = session_catalog.argument(self, self.calls[at], explicit, rule=PAIR,
                                        bind_implicit=None if explicit else self.lsid.name)
        self.calls[at] = call
        self.next()
        self.close()
        return call

    def invalid(self, explicit, foreign):
        # A watch always returns a handle. Read the local error from that
        # handle before and after an unsuccessful attempt to advance it.
        rejected = session_methods.rejected(explicit, foreign)
        owner = {"clientSlot": 1} if foreign else {}
        request = dict(rejected.request)
        del request["observeStream"]
        self.stream(request["api"].removeprefix("mongoc_"), INVALID, request=request)
        issue = rejected.expect.fields["error"]
        status = Call((INVALID,), None,
                      {"api": "mongoc_change_stream_error_document", **owner, "sessionWatch": True},
                      Contains({"success": True, "events": [], "hasError": True, "reply": {}, "error": issue}))
        self.calls.append(status)
        self.stream("change_stream_next", INVALID, request=owner, success=False, absent=("event",))
        self.calls.append(status)
        self.stream("change_stream_destroy", INVALID, request=owner)


def history(scope):
    require(scope in SCOPES, "watch scope")
    c = Watch("session_watch_" + scope)
    session_methods.begin(c)
    explicit = c.observe(scope, True)
    c.observe(scope, False)
    c.invalid(explicit, True)
    c.end()
    c.invalid(explicit, False)
    c.find({}, sort={"_id": 1})
    return next(stable_client.ordinary([SessionClient.finish(c)]))


def histories():
    for scope in SCOPES:
        yield history(scope)


def registered(plan):
    scope = plan.name.removeprefix(PREFIX)
    return scope in SCOPES and same_pattern(history(scope), plan)
