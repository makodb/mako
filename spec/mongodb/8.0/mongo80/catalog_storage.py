"""Record ID declaration profile and temporary collection rename semantics."""

from . import catalog_declarations as catalog
from .oplog_replay import APPLY, applied
from .placement import cursor
from .terms import Bind, Contains, History, Kind, Ref, Step, fail, ok


SUITE = "catalog-storage"
PROFILE = "replicated-record-ids"
FLAG = "featureFlagRecordIdsReplicated"
FIELD = "recordIdsReplicated"
FRAME = ("wire.frame", "wire.body")


def flag(enabled):
    request = {"getParameter": 1, FLAG: 1, "featureCompatibilityVersion": 1, "$db": "admin"}
    reply = ok(**{FLAG: Contains({"value": enabled}), "featureCompatibilityVersion": Contains({"version": "8.0"})})
    return Step((*FRAME, "storage.flag"), request, reply)


def ids(enabled, *, suffix=""):
    label = "enabled" if enabled else "default"
    db = "catalog_record_ids_" + label + suffix
    name = "ordinary"
    steps = [flag(enabled)]

    def add(command, outcome):
        steps.append(Step((*FRAME, "storage.ids"), {**command, "$db": db}, outcome))

    def listed(with_ids, exists=True):
        options = Contains({FIELD: True}) if with_ids else Contains({}, (FIELD,))
        row = Contains({"type": "collection", "name": name, "options": options})
        add({"listCollections": 1, "filter": {"name": name}}, cursor([row] if exists else []))

    def read():
        add({"find": name, "filter": {}}, cursor([{"_id": 1}], db + "." + name))

    if enabled:
        clustered = {"key": {"_id": 1}, "unique": True}
        add({"create": name, "clusteredIndex": clustered, FIELD: True}, fail(72))
        listed(False, False)
        add({"create": name, FIELD: True}, ok())
        listed(True)
        add({"insert": name, "documents": [{"_id": 1}]}, ok(n=1))
        for state, result in ((False, ok()), (False, fail(8650600)), (True, fail(72))):
            add({"collMod": name, FIELD: state}, result)
            listed(False)
            read()
    else:
        add({"create": name, FIELD: True}, catalog.INVALID)
        listed(False, False)
        add({"create": name}, ok())
        listed(False)
    return History("record_ids_" + label, tuple(steps), PROFILE if enabled else "standalone")


def rename(stay, *, suffix=""):
    label = "implicit" if stay is None else "keep" if stay else "clear"
    db = "catalog_temp_" + label + suffix
    source, target = "stage", "renamed"
    entry = {"op": "c", "ns": db + ".$cmd", "o": {"create": source, "temp": 1}}
    steps = [Step((*FRAME, "storage.temp"), {APPLY: [entry], "$db": db}, applied(1))]

    def inspect(name, exists, temp):
        request = {"listCollections": 1, "filter": {"name": name}, "$db": db}
        options = Contains({"temp": True}) if temp else Contains({}, ("temp",))
        uuid = Bind("temp", Kind.UUID) if name == source else Ref("temp", Kind.UUID)
        row = Contains({"name": name, "options": options, "info": Contains({"uuid": uuid})})
        steps.append(Step((*FRAME, "storage.temp"), request, cursor([row] if exists else [])))

    inspect(source, True, True)
    opts = {} if stay is None else {"stayTemp": stay}
    request = {"renameCollection": db + "." + source, "to": db + "." + target, **opts, "$db": "admin"}
    steps.append(Step((*FRAME, "storage.temp"), request, ok()))
    inspect(source, False, False)
    inspect(target, True, stay is True)
    return History("storage_temp_" + label, tuple(steps), "replica")


def temporary():
    return [rename(value) for value in (None, False, True)]


def histories():
    return [ids(False), ids(True), *temporary()]
