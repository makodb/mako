"""Bind the saved session option on both legacy GridFS lookup methods."""

from . import grid_retries, session_catalog, session_methods, stable_client
from .session_client import SessionClient
from .terms import require, same_pattern


SUITE = "session-gridfs"
PREFIX = "driver-session_gridfs_"
PAIR = "client.grid_lookup_session"
HANDLES = "client.grid_session_handles"
METHODS = ("find_with_opts", "find_one_with_opts")


def lookup(c, bucket, method, index):
    file, _ = grid_retries.FILES[index]
    query = {"_id": file.id}
    command = {"find": bucket.files, "filter": query}
    if method == "find_one_with_opts":
        command["limit"] = 1
    bucket.call("gridfs_" + method, "lookup_session", [command], filter=query, opts={},
                sessionLookup=True, result={"id": file.id})
    return session_catalog.argument(c, bucket.calls.pop(), index == 0, rule=PAIR)


def history(method):
    require(method in METHODS, "GridFS lookup method")
    name = "session_gridfs_" + method
    bucket = grid_retries.Named(name, grid_retries.FILES[:2])
    c = SessionClient(name)
    c.calls.extend(bucket.calls)
    bucket.calls.clear()
    session_methods.begin(c)
    _, files, _, chunks, _ = bucket.setup()
    bucket.call("client_get_gridfs", "session_handles", [chunks, files], prefix=name, clientSlot=1)
    c.calls.append(bucket.calls.pop())
    explicit = lookup(c, bucket, method, 0)
    c.calls.extend((explicit, lookup(c, bucket, method, 1)))
    c.calls.append(session_methods.rejected(explicit, True))
    c.end()
    c.calls.append(session_methods.rejected(explicit, False))
    bucket.call("gridfs_destroy", "session_handles", clientSlot=1)
    bucket.call("gridfs_destroy", "session_handles")
    c.calls.extend(bucket.calls)
    return next(stable_client.ordinary([c.finish()]))


def histories():
    for method in METHODS:
        yield history(method)


def registered(plan):
    method = plan.name.removeprefix(PREFIX)
    return method in METHODS and same_pattern(history(method), plan)
