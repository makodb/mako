"""Session ownership on index management and catalog enumeration APIs."""

from dataclasses import replace

from . import session_methods, stable_client
from .catalog_client import CatalogClient
from .session_client import SessionClient
from .terms import Contains, Kind, Ref, require, same_pattern


SUITE = "session-catalog"
PREFIX = "driver-session_catalog_"
PAIR = "client.session_catalog_pair"
COLLECTIONS = ("database_find_collections_with_opts", "database_get_collection_names_with_opts")
DATABASES = ("client_find_databases_with_opts", "client_get_database_names_with_opts")
INDEXES = ("collection_create_indexes_with_opts", "collection_drop_index_with_opts",
           "collection_find_indexes_with_opts")
METHODS = (*COLLECTIONS, *DATABASES, *INDEXES)


class Catalog(SessionClient, CatalogClient):
    def operation(self, method, field):
        start = len(self.calls)
        if method in COLLECTIONS:
            self.collections()
        elif method in DATABASES:
            self.databases("contract")
        elif method == INDEXES[0]:
            self.create([{"keys": {field: 1}}])
        elif method == INDEXES[1]:
            self.remove(field + "_1")
        else:
            self.indexes()
        choices = self.calls[start:]
        del self.calls[start:]
        item, = (s for s in choices if s.request["api"] == "mongoc_" + method)
        return item


def argument(c, call, explicit, *, rule=PAIR, bind_implicit=None):
    request = call.request
    if explicit:
        opts = {**request.get("opts", {}), "sessionId": session_methods.OPTION}
        request = {**request, "opts": opts}
    event, = call.expect.fields["events"]
    cmd = event["command"]
    body = Contains({**cmd.fields, "lsid": {"id": Ref(c.active.name, Kind.UUID4)}}, (*cmd.absent, "txnNumber"))
    expect = replace(call.expect, fields={**call.expect.fields, "events": [{**event, "command": body}]})
    marked = session_methods.mark(replace(call, request=request, expect=expect), explicit, c.active,
                                  bind_implicit=bind_implicit)
    return replace(marked, rules=call.rules if rule in call.rules else (*call.rules, rule))


def history(method):
    require(method in METHODS, "session catalog helper")
    c = Catalog("session_catalog_" + method)
    c.insert([{"_id": 1, "a": 10, "b": 20}])
    c.catalog.exists = True
    if method in INDEXES[1:]:
        c.create([{"keys": {k: 1}} for k in ("a", "b")])
    session_methods.begin(c)
    explicit = argument(c, c.operation(method, "a"), True)
    c.calls.append(explicit)
    c.calls.append(argument(c, c.operation(method, "b"), False))
    c.calls.append(session_methods.rejected(explicit, True))
    c.end()
    c.calls.append(session_methods.rejected(explicit, False))
    if method in INDEXES:
        c.indexes()
    c.find({}, sort={"_id": 1})
    return next(stable_client.ordinary([c.finish()]))


def histories():
    for method in METHODS:
        yield history(method)


def registered(plan):
    method = plan.name.removeprefix(PREFIX)
    return method in METHODS and same_pattern(history(method), plan)
