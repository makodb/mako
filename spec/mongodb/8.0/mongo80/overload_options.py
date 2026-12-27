"""Server-provided backoffs and retriable bulk result pages, kept separate from server configuration."""

from . import fail_points
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, Distance, Long, require


SUITE = "overload-options"
DB, COLLECTION = "backpressure", "examples"
BUSY, AGAIN = "SystemOverloadedError", "RetryableError"
APP = "overloadOverride"
BASES = {"default": None, "half": 50, "wide": Long(50), "zero": 0, "negative": -2,
         "slower": 150, "double": 50.0, "string": "50"}
# Number of failed page requests, labels, maximum adaptive retries, additional page requests.
PAGES = {"plain": (0, (), 2, 0), "once": (1, (BUSY, AGAIN), 2, 1),
         "twice": (2, (BUSY, AGAIN), 2, 2), "limit": (2, (BUSY, AGAIN), 1, 1),
         "off": (1, (BUSY, AGAIN), 0, 0), "busy": (1, (BUSY,), 2, 0),
         "retry": (1, (AGAIN,), 2, 0), "normal": (1, (), 2, 0)}


def fault(name, count, labels):
    data = {"failCommands": [name], "appName": APP, "errorCode": 462, "errorLabels": list(labels)}
    return {"configureFailPoint": "failCommand", "mode": {"times": count}, "data": data}


def backoff(mode):
    require(mode in BASES, "registered base override")
    base = BASES[mode]
    req = {"api": "mongoc_collection_insert_one", "database": DB, "collection": COLLECTION,
           "document": {"_id": 1, "a": 1}, "pinOverloadJitter": True, "observeAttempts": True,
           "enable": fault("insert", 3, (BUSY, AGAIN)), "option": base, "maximum": 2}
    selected = int(base) if type(base) in (int, Long) and base > 0 else 100
    value = "missing" if base is None else type(base).__name__ + ":" + str(base)
    # The C test fixes jitter at one and allows 5 ms for the sum of the two sleeps.
    maximum = 599999 if selected == 50 else 6000 * selected + 600000
    gaps = [Distance(k * selected - 5000, k * selected + 290000) for k in (2000, 4000)]
    expected = {"success": False, "error": 462, "faults": 3, "stored": [],
                "started": ["insert"] * 3, "failed": [462] * 3,
                "correct": True, "bases": [value] * 3, "gapsUS": gaps,
                "durationUS": Distance(6000 * selected - 5000, maximum)}
    name = "overload_base_" + mode
    return Program(name, (Check("insert", req, ("client." + name,), Contains(expected)),),
                   fail_points.PROFILE, SUITE, 0)


def page(mode):
    require(mode in PAGES, "registered bulk pagination case")
    count, labels, maximum, retries = PAGES[mode]
    models = [{"insertOne": {"namespace": DB + "." + COLLECTION, "document": {"_id": i}}} for i in (1, 2)]
    req = {"api": "mongoc_bulkwrite_execute", "models": models, "verboseResults": True,
           "observeServerReplies": True, "observeAttempts": True, "resultPageSize": 1,
           "database": DB, "collection": COLLECTION, "maximum": maximum}
    if count:
        req["enable"] = fault("getMore", count, labels)
    success = count == retries
    expected = {"success": success, "error": None if success else 462, "faults": count,
                "stored": [1, 2], "started": ["bulkWrite"] + ["getMore"] * (1 + retries),
                "failed": [462] * count, "correct": True, "sameCursor": True, "first": [0],
                "next": [1] if success else []}
    expected.update(sameSession=True, cleanup=[] if success else ["killed"],
                    result={"count": 2, "ids": [1, 2] if success else [1]})
    name = "overload_page_" + mode
    return Program(name, (Check("bulkWrite", req, ("client." + name,), Contains(expected)),),
                   fail_points.PROFILE, SUITE, 0)


def histories():
    return [backoff(key) for key in BASES] + [page(key) for key in PAGES]
