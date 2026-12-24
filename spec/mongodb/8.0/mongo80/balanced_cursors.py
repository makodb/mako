"""Public libmongoc connection and service identity across cursor calls."""

from dataclasses import replace

from . import apm, cursor_client, replica, stable_client
from .client import event
from .terms import Bind, Contains, Kind, Long, Ref, ok, require


PIN = "client.balance_cursor"
CLOSE = "client.balance_destroy"
SILENT = "client.balance_buffer"
SERVICE = Ref("pinnedService", Kind.OBJECT_ID)
# Name, total distinct results, number to take before early destruction.
# A partial last batch has an unambiguous zero cursor id.
CASES = (("single", 1, None), ("drain", 3, None), ("twice", 5, None),
         ("buffered", 3, 1), ("boundary", 3, 2), ("continued", 5, 3))


def pinned(call, *, first=False):
    """Bind the service on the explicit greeting and compare every later getter."""
    for cb in call.expect.fields["callbacks"]:
        key = "mongoc_apm_command_" + cb["phase"] + "_get_service_id"
        require(cb["calls"][key] is None, "unmodified direct service predicate")
        cb["calls"][key] = Bind(SERVICE.name, SERVICE.kind) if first else SERVICE
        first = False
    rules = tuple(k for k in call.rules if k != "client.apm_connection")
    return replace(call, rules=(*rules, PIN))


def command(call, operation, response, index=0, *, failure=None):
    call = stable_client.annotate(call, None)
    sent, = call.expect.fields["events"]
    callbacks = apm.pair(sent, operation, response, failure, index)
    fields = {"callbacks": callbacks, **call.expect.fields}
    return pinned(replace(call, rules=(*call.rules, "client.apm_pair"), request={**call.request, "observeApm": True},
                          expect=replace(call.expect, fields=fields)))


def local(call):
    require(not call.expect.fields["events"], "buffered or local operation")
    return replace(call, rules=(*call.rules, SILENT), request={**call.request, "observeApm": True},
                   expect=replace(call.expect, fields={**call.expect.fields, "callbacks": []}))


class Window(cursor_client.Window):
    def inspect(self, *, bind=False):
        # The first reply callback has already bound the handle. Even
        # the first public getter must compare against the actual reply.
        super().inspect(bind=False)

    def record(self, api, rule, result, *, args=None, started=None, absent=()):
        super().record(api, rule, result, args=args, started=started, absent=absent)
        call = self.calls.pop()
        if started is None:
            self.calls.append(local(call))
            return
        if call.command == "killCursors":
            reply = ok(cursorsKilled=[self.cursor], cursorsNotFound=[], cursorsAlive=[], cursorsUnknown=[])
            self.calls.append(command(call, 2, reply))
            return
        first = call.command == "find"
        require((first or call.command == "getMore") and self.position > 0, "find or continuation")
        slot = "firstBatch" if first else "nextBatch"
        handle = self.cursor if self.held else Long(0)
        if first and self.held:
            handle = Bind(self.cursor.name, Kind.LIVE_CURSOR)
        offset = self.position - 1
        cursor = {"ns": "contract." + self.collection, "id": handle, slot: self.rows[offset:self.end]}
        self.calls.append(command(call, 1, ok(cursor=Contains(cursor)), offset // self.size))

    def abandon(self):
        require(self.live and self.held and not self.done, "destroy a cursor with a live server handle")
        self.record("cursor_destroy", CLOSE, {},
                    started=event({"killCursors": self.collection, "cursors": [self.cursor]}))
        self.live = False


def program(label, count, stop):
    require((label, count, stop) in CASES, "registered balanced cursor schedule")
    c = Window("balanced_" + label)
    c.insert([{"_id": i} for i in range(count)], many=True)
    c.calls[0] = stable_client.annotate(c.calls[0], None)
    setup = apm.start()
    setup[-1] = pinned(setup[-1], first=True)
    c.calls.extend(setup)
    c.open()
    c.batch(2)
    if stop is None:
        while not c.done:
            c.advance()
        c.close()
    else:
        for _ in range(stop):
            c.advance()
        c.abandon()
    c.find({}, sort=c.order)
    cursor = {"ns": "contract." + c.collection, "id": Long(0), "firstBatch": c.rows}
    c.calls.append(command(c.calls.pop(), 3, ok(cursor=Contains(cursor))))
    c.calls.append(apm.registration(apm.INSTALL, clear=True))
    return replace(c.finish(), profile=replica.BALANCED)


def histories():
    return [program(*case) for case in CASES]
