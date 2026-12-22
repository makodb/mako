"""Collection calls with direct parameters, flags and retained index models."""
from copy import deepcopy
from dataclasses import replace

from . import preferred_output, renames, replica
from .atomic_client import AtomicClient
from .catalog_client import CatalogClient
from .client import Client
from .terms import Contains, Number, ok, require


SUITE = "collection-api"
OWNER = "client.model_owner"


def direct(c, api, rule, *, args=None, reply=False, command=None):
    """Use the same database transition, but the direct C return type."""
    step = c.calls.pop()
    req = {k: v for k, v in step.request.items() if k != "opts"}
    req.update(api="mongoc_collection_" + api, **(args or {}))
    fields = dict(step.expect.fields)
    absent = step.expect.absent
    if not reply:
        fields.pop("reply", None)
        absent += ("reply",)
    if command:
        first, *rest = fields["events"]
        fields["events"] = [{**first, "command": command}, *rest]
    rules = (rule, "client.monitor") if fields["events"] else (rule,)
    c.calls.append(replace(step, rules=rules, request=req, expect=Contains(fields, absent)))


def inserts(c):
    for key, n in ((1, 8), (1, 99), (2, 5), (3, 3)):
        c.insert([{"_id": key, "n": n}])
        direct(c, "insert", "client.flags_insert")
    c.find({}, sort={"_id": 1})


def write_flags():
    c = Client("collection_flags")
    inserts(c)
    for selector, update, multi, upsert in (
        ({"_id": 1}, {"_id": 1, "n": 1}, False, False),
        ({"_id": 4}, {"$set": {"n": 11}}, False, True),
        ({"n": {"$lt": 10}}, {"$inc": {"n": 10}}, True, False),
    ):
        c.update(selector, update, many=multi, upsert=upsert)
        args = {"multi": multi, "upsert": upsert}
        body = {"q": selector, "u": update, **args}
        command = Contains({"update": c.collection, "updates": [Contains(body)]})
        direct(c, "update", "client.flags_update", args=args, command=command)
        c.find({}, sort={"_id": 1})
    # The single case has one possible match. Avoid relying on natural order.
    for selector, single in (({"_id": 4}, True), ({"n": {"$gt": 12}}, False), ({}, False)):
        c.delete(selector, many=not single)
        direct(c, "remove", "client.flags_remove", args={"single": single})
        c.find({}, sort={"_id": 1})
    return c.finish()


def modify():
    c = AtomicClient("collection_direct_modify")
    c.insert([{"_id": i, "n": n} for i, n in enumerate((8, 3, 6), 1)], many=True)
    for method, options in (
        ("findOneAndUpdate", {"filter": {}, "sort": {"n": 1}, "projection": {"n": 1, "_id": 0},
                              "update": {"$inc": {"n": 1}}}),
        ("findOneAndReplace", {"filter": {"_id": 3}, "replacement": {"n": 0}, "returnDocument": "After"}),
        ("findOneAndUpdate", {"filter": {"_id": 9}, "update": {"$set": {"n": 12}},
                              "returnDocument": "After", "upsert": True}),
        ("findOneAndDelete", {"filter": {}, "sort": {"n": -1}}),
        ("findOneAndDelete", {"filter": {"_id": 9}}),
    ):
        c.modify(method, options)
        direct(c, "find_and_modify", "client.flags_modify", reply=True)
    c.find({}, sort={"_id": 1})
    return c.finish()


def rename(drop):
    c = Client("collection_direct_rename_" + str(int(drop)))
    c.insert(renames.ROWS[:1])
    target = c.collection + "_new"
    if drop:
        other = Client(c.name + "_new")
        other.insert(renames.OTHER)
        c.calls.extend(other.calls)
    source = c.collection
    renames.rename(c, target, drop=drop, occupied=drop)
    body = {"renameCollection": "contract." + source, "to": "contract." + target}
    if drop:
        body["dropTarget"] = True
    direct(c, "rename", "client.plain_rename",
           command=Contains(body, () if drop else ("dropTarget",)))
    c.data = {}
    c.find({}, sort={"_id": 1})
    return c.finish()


class Owned(CatalogClient):
    def __init__(self):
        super().__init__("collection_retained_models")
        self.live = {}

    def acquire(self, slot, model):
        require(type(slot) is int and slot in (0, 1) and slot not in self.live, "free model slot")
        self.live[slot] = deepcopy(model)
        self.record("index_model_new", OWNER, args={"modelSlot": slot, **deepcopy(model)})

    def release(self, slot):
        require(slot in self.live, "model already released")
        del self.live[slot]
        self.record("index_model_destroy", OWNER, args={"modelSlot": slot})

    def submit(self, slots):
        require(slots and len(set(slots)) == len(slots) and set(slots) <= self.live.keys(), "live distinct models")
        self.create([self.live[i] for i in slots])
        step = self.calls.pop()
        req = {k: v for k, v in step.request.items() if k != "models"}
        self.calls.append(replace(step, request={**req, "modelSlots": slots},
                                  rules=(*step.rules, "client.owned_indexes")))

    def drop(self, name=None):
        self.remove(name)
        cmd = {"drop": self.collection} if not name else {"dropIndexes": self.collection, "index": name}
        direct(self, "drop_index" if name else "drop", "client.plain_drop", command=Contains(cmd, ("comment",)))

    def finish(self):
        require(not self.live, "unreleased model")
        return super().finish()


def count(c, *, inherited=False):
    c.insert([{"_id": 1, "x": 4}, {"_id": 2, "x": 5}], many=True)
    c.catalog.exists = True
    command = {"count": c.collection, "query": {"x": {"$gt": 4}}}
    opts = {"comment": "explicit count"}
    args = {"command": command, "opts": opts}
    if inherited:
        args["ownerPreference"] = preferred_output.PREFERENCE.copy()
    c.call("command_with_opts", args, ("client.raw_collection",),
           [{**command, **opts}], absent=("$readPreference",), reply=ok(n=Number(1, True)))


def routed_count():
    c = Client("collection_routed_count")
    count(c, inherited=True)
    return replace(c.finish(), profile=replica.ROUTER)


def catalog():
    c = Owned()
    count(c)
    c.acquire(0, {"keys": {"x": 1}, "options": {"name": "ordered_x", "unique": True}})
    c.acquire(1, {"keys": {"y": -1}})
    c.submit([1, 0])
    c.release(0)
    c.release(1)
    c.indexes()
    c.drop("ordered_x")
    c.indexes()
    c.acquire(0, {"keys": {"z": 1}})
    c.submit([0])
    c.release(0)
    c.indexes()
    c.drop()
    c.collections()
    return c.finish()


def histories():
    return [write_flags(), modify(), rename(False), rename(True), catalog(), routed_count()]
