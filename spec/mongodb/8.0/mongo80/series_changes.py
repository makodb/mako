"""Time series option changes and mutation of existing measurements."""

from .catalog_client import CatalogClient
from .measurements import CUSTOM, META, SPANS, Series, valid
from .terms import Contains, IfPresent, Kind, Millis, Number, OneOf, fail, ok, require


def width(fields):
    if "granularity" in fields:
        return SPANS[fields["granularity"]]
    return fields.get("bucketMaxSpanSeconds", SPANS["seconds"])


class MutableSeries(Series):
    def window(self, **changes):
        current = self.settings["timeseries"]
        update = changes["timeseries"]
        allowed = (len(changes) == 1 and set(update) <= {"granularity", *CUSTOM}
                   and valid({"timeseries": {**META, **update}})
                   and width(update) >= width(current))
        if allowed:
            identity = {k: v for k, v in current.items() if k in META}
            self.settings = {**self.settings, "timeseries": {**identity, **update}}
        self.step("series.window", {"collMod": self.name, **changes}, ok() if allowed else fail())
        self.catalog()

    def lifetime(self, value):
        require(value == "off" or type(value) is int and value >= 0, "valid time series lifetime")
        self.step("series.lifetime", {"collMod": self.name, "expireAfterSeconds": value}, ok())
        self.settings = {**self.settings, "expireAfterSeconds": value}
        self.catalog()

    def update(self, selector, update, *, multi=True, upsert=False):
        require(self.settings["timeseries"] == META, "simple metadata collection")
        statement = {"q": selector, "u": update, "multi": multi, "upsert": upsert}
        cmd = {"update": self.name, "updates": [statement]}
        if not (multi and not upsert and set(selector) == {"meta"}
                and set(update) == {"$set"} and set(update["$set"]) == {"meta"}):
            error = Contains({"index": Number(0, True), "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY})
            rejected = Contains({"ok": Number(1), "n": Number(0), "nModified": Number(0),
                                 "writeErrors": [error]}, ("writeConcernError", "upserted"))
            self.step("series.update_reject", cmd, OneOf((fail(), rejected)))
            return
        matched = modified = 0
        for i, row in enumerate(self.rows):
            if row["meta"] == selector["meta"]:
                matched += 1
                new = {**row, **update["$set"]}
                modified += int(row != new)
                self.rows[i] = new
        self.step("series.update", cmd, ok(n=Number(matched, True), nModified=Number(modified, True)))

    def delete(self, selector, *, many):
        require(set(selector) == ({"meta"} if many else {"time"}), "simple time series deletion")
        key, = selector
        victims = [i for i, row in enumerate(self.rows) if row[key] == selector[key]]
        require(many or len(victims) == 1, "unique time selector")
        self.rows = [row for i, row in enumerate(self.rows) if i not in victims]
        cmd = {"delete": self.name, "deletes": [{"q": selector, "limit": 0 if many else 1}]}
        self.step("series.delete", cmd, ok(n=Number(len(victims), True)))

def populated(name):
    s = MutableSeries("change_" + name)
    s.create(META)
    s.insert([{"_id": 1, "time": Millis(1000 * i), "meta": label, "value": 2 * i}
              for i, label in enumerate(("west", "east", "west", "west"), 1)])
    return s


def change():
    s = populated("rows")
    s.update({"meta": "west"}, {"$set": {"meta": "north"}})
    s.find()
    s.delete({"time": Millis(3000)}, many=False)
    s.find()
    s.delete({"meta": "north"}, many=True)
    s.find()
    return s.finish()


def histories():
    s = MutableSeries("granularity")
    s.create({**META, "granularity": "seconds"})
    for unit in ("minutes", "seconds", "hours", "minutes"):
        s.window(timeseries={"granularity": unit})
    yield s.finish()
    s = MutableSeries("span")
    s.create({**META, **CUSTOM})
    for span in (7200, 3600):
        s.window(timeseries=dict.fromkeys(CUSTOM, span))
    s.window(timeseries={"bucketMaxSpanSeconds": 86400})
    s.window(timeseries=dict.fromkeys(CUSTOM, 86400), expireAfterSeconds=7200)
    yield s.finish()
    s = MutableSeries("expiration")
    s.create(META)
    for seconds in (86400, 604801, "off"):
        s.lifetime(seconds)
    yield s.finish()
    yield change()
    s = populated("unchanged")
    for name in ("west", "absent"):
        s.update({"meta": name}, {"$set": {"meta": name}})
        s.find()
    yield s.finish()
    selector = {"meta": "west"}
    modify = {"$set": {"meta": "north"}}
    for name, where, update, options in (
            ("match", {"value": 2}, modify, {}),
            ("measurement", selector, {"$set": {"value": 1}}, {}),
            ("replacement", selector, {"meta": "north"}, {}),
            ("one", selector, modify, {"multi": False}),
            ("upsert", {"meta": "absent"}, modify, {"upsert": True})):
        s = populated(name)
        s.update(where, update, **options)
        s.find()
        yield s.finish()


def client():
    # Compile the successful row transitions to typed C calls. Keep query
    # and count expectations tied to the same sequence of measurements.
    c = CatalogClient("series_modify")
    name = c.collection
    rule = "client.series_modify"
    for step in change().steps:
        cmd = dict(step.request)
        cmd.pop("$db")
        cmd[step.command] = name
        expected = step.expect.fields
        if step.command == "create":
            c.record("database_create_collection", rule, cmd, args={"opts": {"timeseries": META}}, name=name)
        elif step.command == "insert":
            c.call("insert_many", {"documents": cmd["documents"]}, (rule, "client.batch"), [cmd],
                   reply=Contains({"insertedCount": expected["n"].value}))
        elif step.command == "update":
            statement, = cmd["updates"]
            cmd["updates"] = [Contains({**statement, "upsert": IfPresent(False)})]
            result = {"matchedCount": expected["n"].value, "modifiedCount": expected["nModified"].value,
                      "upsertedCount": 0}
            c.call("update_many", {"filter": statement["q"], "update": statement["u"]}, (rule, "client.update"),
                   [cmd], reply=Contains(result, ("upsertedId",)))
        elif step.command == "delete":
            statement, = cmd["deletes"]
            cmd["deletes"] = [Contains(statement)]
            c.call("delete_one" if statement["limit"] else "delete_many", {"filter": statement["q"]},
                   (rule, "client.delete"), [cmd], reply=Contains({"deletedCount": expected["n"].value}))
        else:
            require(step.command == "find", "known typed operation")
            c.call("find_with_opts", {"filter": {}, "opts": {"sort": cmd["sort"]}}, (rule, "client.find"),
                   [cmd], rows=expected["cursor"].fields["firstBatch"])
    return c.finish()
