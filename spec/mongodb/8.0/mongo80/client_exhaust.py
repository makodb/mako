"""Independent libmongoc receive and request-flag predicates for OP_MSG."""

from dataclasses import dataclass
from itertools import product

from .client import Call, ClientHistory, event
from .exhaust import ALLOWED, rows
from .terms import Contains, Long, Number, require


API = "mongoc_collection_find_with_opts"
COLLECTION = "flow_peer"
CURSOR = Long(123)
ABSENT = ("exhaust", "lsid", "txnNumber")


@dataclass(frozen=True)
class Exchange:
    # None means that a pushed reply must follow the preceding reply.
    request: dict | None
    reply: dict
    more: bool
    flag_mask: int = 0xffffffff
    flags: int = 0

    def __post_init__(self):
        cursor = self.reply["cursor"]
        require(type(self.more) is bool and (not self.more or cursor["id"] == CURSOR),
                "only a live cursor may continue")
        require(self.request is not None or "nextBatch" in cursor, "push only on getMore")
        require(self.flags in (0, ALLOWED) and self.flag_mask in (0xffffffff, 0xffffffff ^ ALLOWED),
                "known flag predicate")
        if self.request is not None:
            if self.request["name"] == "find":
                require(not self.more and (not self.flags or self.flag_mask == 0xffffffff),
                        "initial cursor reply with an explicit flag verdict")
            else:
                require(self.request["name"] == "getMore" and self.flags == ALLOWED
                        and self.flag_mask == 0xffffffff, "getMore must request exhaust")


def batch(items, *, first=False, live=False):
    cursor = {"id": CURSOR if live else Long(0), "ns": "contract." + COLLECTION,
              "firstBatch" if first else "nextBatch": items}
    return {"ok": 1.0, "cursor": cursor}


@dataclass(frozen=True)
class Case:
    # The initial find flag gets its own verdict. The eight handoff
    # predicates exclude that bit only on the first find in each case.
    handoffs: tuple[bool, ...] | None
    release: bool = False

    def __post_init__(self):
        require(type(self.release) is bool and (not self.release or self.handoffs is None),
                "separate initial flag check")
        require(self.handoffs is None or type(self.handoffs) is tuple and len(self.handoffs) == 3
                and all(type(x) is bool for x in self.handoffs), "three binary continuation choices")

    @property
    def name(self):
        if self.release:
            return "exhaust_find_flag_261"
        return ("exhaust_find_flag" if self.handoffs is None else
                "exhaust_turns_" + "".join(str(int(x)) for x in self.handoffs))

    @property
    def rules(self):
        if self.release:
            return ("client.exhaust_find_261",)
        return ("client.exhaust_flag",) if self.handoffs is None else ("client.exhaust_receive",)

    def hello(self):
        return {"ok": 1.0, "ismaster": True, "helloOk": True, "minWireVersion": 0, "maxWireVersion": 25,
                "maxWriteBatchSize": 100_000, "maxBsonObjectSize": 16 * 1024 * 1024,
                "maxMessageSizeBytes": 48_000_000}

    def compile(self):
        def call(selector, opts, events, data):
            request = {"api": API, "collection": COLLECTION, "filter": selector, "opts": opts}
            result = Contains({"events": events, "success": True, "rows": data}, ("error",))
            return Call(self.rules, "find", request, result)

        data = rows()
        opts = {"sort": {"_id": 1}, "batchSize": 2, "exhaust": True}
        first = event({"find": COLLECTION, "filter": {}, "sort": opts["sort"],
                       "batchSize": Number(2, True)}, ABSENT)
        if self.handoffs is None:
            plan = ClientHistory(self.name, (call({}, opts, [first], data[:1]),))
            return plan, (Exchange(first, batch(data[:1], first=True), False,
                                   flags=ALLOWED if self.release else 0),)

        refresh = event({"getMore": CURSOR, "collection": COLLECTION, "batchSize": Long(2)}, ABSENT)
        script = [Exchange(first, batch(data[:2], first=True, live=True), False,
                           flag_mask=0xffffffff ^ ALLOWED)]
        for start, more in zip(range(2, 9, 2), (*self.handoffs, False), strict=True):
            result = batch(data[start:start+2], live=start+2 < len(data))
            if script[-1].more:
                script.append(Exchange(None, result, more))
            else:
                script.append(Exchange(refresh, result, more, flags=ALLOWED))
        selector = {"_id": 8}
        last = event({"find": COLLECTION, "filter": selector}, ABSENT)
        script.append(Exchange(last, batch(data[-1:], first=True), False))
        steps = (call({}, opts, [first, *([refresh] * 4)], data),
                 call(selector, {}, [last], data[-1:]))
        return ClientHistory(self.name, steps), tuple(script)


CASES = (Case(None), Case(None, release=True), *(Case(bits) for bits in product((False, True), repeat=3)))
