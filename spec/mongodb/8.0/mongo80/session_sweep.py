"""Short-lived server sessions and best-effort client cleanup on a private peer."""

from dataclasses import dataclass

from . import monitored_concern, session_retire
from .client import Call, ClientHistory
from .terms import Bind, Contains, Kind, Ref, ok, require


APIS = ("mongoc_client_start_session", "mongoc_client_command_with_opts",
        "mongoc_client_session_destroy", "mongoc_client_destroy")
STALE = "client.session_minute"
KEEP = "client.session_recent"
ERROR = "client.session_cleanup_error"


@dataclass(frozen=True)
class Case:
    minutes: int
    reject: bool

    def __post_init__(self):
        require(type(self.minutes) is int and self.minutes in (1, 2, 30)
                and type(self.reject) is bool and not (self.reject and self.minutes == 1),
                "bounded session timeouts and cleanup reply")

    @property
    def name(self):
        return f"peer_session_pool_{self.minutes}_" + ("rejected" if self.reject else "ordinary")

    @property
    def rules(self):
        primary = STALE if self.minutes == 1 else KEEP
        return (primary, ERROR) if self.reject else (primary,)

    def hello(self):
        return {**monitored_concern.Case().hello(), "logicalSessionTimeoutMinutes": self.minutes}

    def compile(self):
        calls = []
        replies = []

        def add(api, request, events, **fields):
            expect = Contains({"success": True, "events": events, **fields}, ("error",))
            calls.append(Call(self.rules, events[0]["name"] if events else None,
                              {"api": api, **request}, expect))

        first = Bind("first", Kind.UUID4)
        reuse = Ref(first.name, first.kind)
        second = Bind("second", Kind.UUID4, fresh=True) if self.minutes == 1 else reuse
        for ident in (first, second):
            add(APIS[0], {}, [])
            ping = session_retire.session_event("ping", {"ping": 1, "lsid": {"id": ident}})
            request = {"command": {"ping": 1}, "database": "admin", "useSession": True}
            add(APIS[1], request, [ping], reply=ok())
            replies.append({"ok": 1.0})
            add(APIS[2], {}, [])
        ending = []
        if self.minutes > 1:
            ending.append(session_retire.session_event("endSessions", {"endSessions": [{"id": reuse}]}))
            failure = {"ok": 0.0, "code": 8, "errmsg": "scripted cleanup failure"}
            replies.append(failure if self.reject else {"ok": 1.0})
        add(APIS[3], {}, ending)
        return ClientHistory(self.name, tuple(calls), profile="replica"), tuple(replies)


CASES = (Case(1, False), Case(2, False), Case(2, True), Case(30, False), Case(30, True))
