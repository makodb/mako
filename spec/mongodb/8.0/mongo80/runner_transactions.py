"""First-statement validation and transactional creation on one writable replica."""

from copy import deepcopy
from dataclasses import replace

from . import stable_client
from .catalog_client import CatalogClient
from .client import Call, Client
from .commit_programs import Commits
from .terms import Contains, Kind, ok, require
from .transaction_client import State


INVALID = "client.runner_starting"
CREATE = "client.runner_catalog"
OBSERVER = "client.runner_visibility"
INDEX = {"name": "x_1", "key": {"x": 1}}


def invalid():
    c = Commits(0, False, prefix="runner_catalog")
    c.begin(w=None)
    Client.call(c, "update_one", {"filter": {"_id": 1}, "update": {"x": 1}, "useSession": True},
                ("client.invalid", INVALID), [], success=False, local_command="update",
                error=Contains({"domain": "command", "invalidArgument": True, "message": Kind.NONEMPTY}))
    require(c.state is State.STARTING and c.empty, "local error preserves transaction state")
    c.inspect()
    c.complete(False)
    c.end()
    return c.finish()


def inspect(c, catalog, index):
    """The second client can see only the committed catalog."""
    other = CatalogClient(c.name)
    other.catalog = catalog
    if index:
        other.indexes()
    else:
        cmd = {"listCollections": 1, "filter": {"name": c.collection}}
        other.record("database_has_collection", "client.collection_exists", cmd, exists=catalog.exists,
                     errorDomain=0, errorCode=0, errorMessage="")
    call, = other.calls
    c.calls.append(replace(call, request={**call.request, "clientSlot": 1}, rules=(*call.rules, OBSERVER)))


def create(index, *, commit=True):
    require(type(index) is type(commit) is bool, "catalog transaction flags")
    c = Commits((2 if index else 1) + (0 if commit else 2), False, prefix="runner_catalog")
    c.catalog.transition({"create": c.collection}, "contract", c.collection, c.data, set())
    # The fixture is created by the observer before the monitored client starts.
    setup = c.calls.pop(0)
    actor = Call((OBSERVER,), None, {"api": "mongoc_client_new", "clientSlot": 1},
                 Contains({"events": [], "success": True}, ("error",)))
    c.calls[:0] = [actor, replace(setup, request={**setup.request, "clientSlot": 1}, rules=(*setup.rules, OBSERVER))]
    drop = {"drop": c.collection}
    c.catalog.transition(drop, "contract", c.collection, c.data, set())
    Client.call(c, "drop_with_opts", {}, ("client.index_drop",), [drop], absent=("writeConcern",))
    c.begin(w=None)
    pending = deepcopy(c.catalog)
    pending.transition({"create": c.collection}, "contract", c.collection, c.data, set())
    if index:
        cmd = {"createIndexes": c.collection, "indexes": [INDEX]}
        pending.transition(cmd, "contract", c.collection, c.data, set())
        models = [{"keys": INDEX["key"], "options": {"name": INDEX["name"]}}]
        c.call("create_indexes_with_opts", {"models": models}, (CREATE,), [cmd], reply=ok())
    else:
        c.call("create_collection", {}, (CREATE,), [{"create": c.collection}], name=c.collection)
        call = c.calls.pop()
        c.calls.append(replace(call, request={**call.request, "api": "mongoc_database_create_collection"}))
    inspect(c, c.catalog, index)
    c.terminal(commit)
    if commit:
        c.catalog = pending
    inspect(c, c.catalog, index)
    c.end()
    return c.finish()


def histories():
    return list(stable_client.ordinary([invalid(), create(False), create(True),
                                        create(False, commit=False), create(True, commit=False)]))
