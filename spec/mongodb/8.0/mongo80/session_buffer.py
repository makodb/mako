"""Watch implicit session return while an application still holds unread rows."""

from dataclasses import replace

from . import stable_client
from .client import Call
from .cursor_client import Window
from .terms import Bind, Contains, DifferentFrom, Kind, Ref, require


SUITE = "session-buffer"
FIRST = "client.session_buffer_first"
FINAL = "client.session_buffer_more"
HELD = "client.session_buffer_live"
LSID = Ref("windowSession", Kind.UUID4)


class Buffer(Window):
    def __init__(self, paged):
        super().__init__("implicit_more" if paged else "implicit_first")
        self.rule = FINAL if paged else FIRST

    def record(self, api, rule, result, *, args=None, started=None, absent=()):
        if started:
            cmd = started["command"]
            value = Bind(LSID.name, LSID.kind) if started["name"] == "find" else LSID
            fields = {**cmd.fields, "lsid": {"id": value}}
            started = {**started, "command": replace(cmd, fields=fields,
                                                    absent=(*cmd.absent, "txnNumber", "autocommit"))}
        super().record(api, rule, result, args=args, started=started, absent=absent)
        if started or api == "cursor_next":
            step = self.calls[-1]
            self.calls[-1] = replace(step, rules=(*step.rules, self.rule))

    def handle(self, api, rule, **fields):
        name = "mongoc_client_" + api
        expected = Contains({"success": True, "events": [], **fields}, ("error",))
        self.calls.append(Call((rule,), None, {"api": name}, expected))

    def borrow(self):
        require(self.live and self.position < self.end and self.primed, "buffered row remains")
        rule = HELD if self.held else self.rule
        self.handle("start_session", rule)
        self.handle("session_get_lsid", rule, lsid={"id": DifferentFrom(LSID) if self.held else LSID})
        self.handle("session_destroy", rule)


def histories():
    for paged in (False, True):
        c = Buffer(paged)
        c.insert([{"_id": i, "x": i + 10} for i in range(5 if paged else 2)], many=True)
        c.open()
        if paged:
            c.batch(3)
        c.advance()
        if paged:
            c.borrow()
            for _ in range(3):
                c.advance()
        require(not c.held and c.position + 1 == len(c.rows), "one last buffered row")
        c.borrow()
        c.advance()
        c.advance()
        c.close()
        yield from stable_client.ordinary([replace(c.finish(), profile="replica")])
