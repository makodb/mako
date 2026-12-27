"""Shard public measurements through a router with a single config shard."""

from dataclasses import replace

from . import replica
from .catalog_client import CatalogClient
from .client import simple_commands
from .measurements import Series, batch, drain
from .routing import admin
from .terms import Bag, Contains, Kind, Millis, OrderedDocument, fail, ok, require


def eligible(fields, key):
    meta, stamp = fields["metaField"], fields["timeField"]
    for i, (field, mode) in enumerate(key.items()):
        ranged = type(mode) is int and mode == 1
        if field == stamp:
            if not ranged or i != len(key) - 1:
                return False
        elif field == meta or field.startswith(meta + ".") and not field.endswith("."):
            if not ranged and mode != "hashed":
                return False
        else:
            return False
    return bool(key)


class Routed(Series):
    def __init__(self, name):
        super().__init__("shard_" + name)
        self.namespace = "sensors." + self.name
        self.shard_key = None
        self.support = None

    def finish(self):
        return replace(super().finish(), profile=replica.ROUTER)

    def hashed(self):
        key = {"metadata.location": "hashed"}
        self.support = {"name": "by_location", "key": key}
        self.step("route_series.support", {"createIndexes": self.name, "indexes": [self.support]}, ok())

    def shard(self, key, fields=None):
        require(self.shard_key is None and (self.settings is None) == (fields is not None),
                "new series supplies options and existing series reuses its own")
        command = {"shardCollection": self.namespace, "key": key}
        if fields:
            command["timeseries"] = fields
        if not eligible(fields or self.settings["timeseries"], key):
            self.steps.append(admin("route_series.reject", command, fail()))
            return
        if self.rows and not (self.support and self.support["key"] == key):
            require(key == {"metadata.location": "hashed"}, "no supporting compound prefix")
            self.steps.append(admin("placement.required", command, fail()))
            return
        if fields:
            self.settings = {"timeseries": fields}
        self.shard_key = key
        self.steps.append(admin("route_series.new" if fields else "route_series.existing", command, ok()))

    def verify_indexes(self):
        require(self.shard_key, "sharded series")
        default, = self.default_indexes()
        name = self.support["name"] if self.support else Kind.NONEMPTY
        shard = Contains({"key": OrderedDocument(self.shard_key), "name": name})
        self.step("route_series.index", {"listIndexes": self.name}, batch(self.namespace, Bag([default, shard])))


def declaration(granularity="hours"):
    return {"timeField": "timestamp", "metaField": "metadata", "granularity": granularity}


def reading(sensor):
    return {"_id": 1, "metadata": {"sensorId": sensor, "location": "USA" if sensor == 1 else "Canada"},
            "timestamp": Millis(1629504010000 + sensor * 1000), "speed": 50 + sensor}


def fresh(name):
    s = Routed(name)
    s.shard({"metadata.sensorId": 1}, declaration())
    s.catalog()
    s.verify_indexes()
    s.insert([reading(2), reading(1)])
    s.find()
    return s.finish()


def existing():
    s = Routed("existing")
    s.create(declaration("minutes"))
    s.insert([reading(1)])
    s.hashed()
    s.shard({"metadata.location": "hashed"})
    s.catalog()
    s.verify_indexes()
    s.insert([reading(2)])
    s.find()
    return s.finish()


def histories():
    yield fresh("new")
    yield existing()
    s = Routed("missing_index")
    s.create(declaration("minutes"))
    s.insert([reading(1)])
    s.shard({"metadata.location": "hashed"})
    s.indexes()
    s.find()
    yield s.finish()
    for name, key in (("value", {"speed": 1}), ("id", {"_id": 1}),
                      ("hashed_time", {"timestamp": "hashed"}),
                      ("time_first", {"timestamp": 1, "metadata.sensorId": 1})):
        s = Routed("reject_" + name)
        s.create(declaration())
        s.shard(key)
        require(s.shard_key is None, "disallowed time series key")
        s.catalog()
        s.insert([reading(1)])
        s.find()
        yield s.finish()
    s = Routed("batches")
    s.shard({"metadata.sensorId": 1}, declaration())
    s.insert([reading(i) for i in (3, 1, 2)])
    s.batches()
    yield s.finish()


def client():
    plan = simple_commands("shard_measurements", "client.route_series", fresh("client").steps)
    return replace(plan, profile=replica.ROUTER)


def client_batches():
    s = Routed("cursor_call")
    s.namespace = "contract." + s.name
    s.shard({"metadata.sensorId": 1}, declaration())
    c = CatalogClient(s.name)
    c.collection = s.name
    c.calls.extend(simple_commands("route_cursor", "client.route_cursor", s.steps).steps)
    plan = drain(c, s, [reading(i) for i in (3, 1, 2)])
    return replace(plan, profile=replica.ROUTER)
