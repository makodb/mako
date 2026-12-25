"""Change-stream token position inside a batch of multiple events."""

from . import stable_client
from .stream_client import WatchClient
from .streams import Change, event
from .terms import Bind, Kind, Ref, same_pattern

PREFIX = "driver-stream_position_"
PAGE = "client.stream_page"
LOCAL = "client.stream_buffered"
EARLY = "client.stream_position"
LAST = "client.stream_page_end"
RULES = (PAGE, LOCAL, EARLY, LAST)


def inserted(c, doc, token):
    ns = {"db": "contract", "coll": c.collection}
    return event(Change("insert", doc["_id"], None, doc), ns, token, Kind.LOGICAL_TIME)


def cached(c, token, final):
    c.status()
    c.stream("change_stream_get_resume_token", LAST if final else EARLY, token=token)


def history(filtered):
    c = WatchClient("position_" + ("filtered" if filtered else "full"))
    pipeline = [{"$match": {"fullDocument.keep": True}}] if filtered else []
    c.watch(pipeline, batch_size=5 if filtered else 3)
    visible = [{"_id": key, "keep": True} for key in (1, 2, 3)]
    c.insert(visible + ([{"_id": 4, "keep": False}] if filtered else []), many=True)
    for i, doc in enumerate(visible):
        last = i + 1 == len(visible)
        name = f"change{i}"
        token = Kind.TOKEN if last else Bind(name, Kind.TOKEN, fresh=True)
        change = inserted(c, doc, token)
        if i == 0:
            c.stream("change_stream_next", PAGE, request={"observeStream": True},
                     commands=[c.continuation(c.cursor)], batches=c.batch(c.cursor, len(visible)), event=change)
        else:
            c.stream("change_stream_next", LOCAL, event=change)
        cached(c, c.token if last else Ref(name, Kind.TOKEN), last)
    return c.finish()


def histories():
    yield from stable_client.ordinary([history(False), history(True)])


def registered(plan):
    return any(same_pattern(plan, p) for p in histories())
