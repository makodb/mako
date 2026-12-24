"""Time series measurements have sequence identity independent of the public _id."""

from dataclasses import replace

from .catalog_client import CatalogClient
from .client import Call, event
from .terms import Bag, Bind, CollectionOf, Contains, History, IfPresent, Kind, Long, Millis
from .terms import NamespaceIn, Number, OneOf, OrderedDocument, Ref, Step, fail, ok, require

DRIVER = "historical-series"
DEFAULT = {"timeField": "time"}
META = {**DEFAULT, "metaField": "meta"}
CUSTOM = {"bucketMaxSpanSeconds": 3600, "bucketRoundingSeconds": 3600}
SPANS = {"seconds": 3600, "minutes": 86400, "hours": 2592000}


def valid(options):
    require(set(options) <= {"timeseries", "expireAfterSeconds", "capped", "size"}, "time series options")
    fields = options["timeseries"]
    require(set(fields) <= {*META, "granularity", *CUSTOM}, "time series fields")
    stamp = fields.get("timeField")
    if (type(stamp) is not str or not stamp or "." in stamp or options.get("capped")
            or ("metaField" in fields and (type(fields["metaField"]) is not str
                                           or "." in fields["metaField"]
                                           or fields["metaField"] in ("_id", stamp)))):
        return False
    if set(fields).intersection(CUSTOM):
        span = fields.get("bucketMaxSpanSeconds")
        return ("granularity" not in fields and type(span) is int and 1 <= span <= 31536000
                and type(fields.get("bucketRoundingSeconds")) is int and fields["bucketRoundingSeconds"] == span)
    return fields.get("granularity", "seconds") in SPANS


def batch(ns, rows):
    return ok(cursor=Contains({"id": Long(0), "ns": ns, "firstBatch": rows}))


def batch_input():
    return [{"_id": 1, "time": Millis(1552949630480 + n), "meta": n} for n in (3, 1, 2)]


class Series:
    def __init__(self, name):
        self.name = "series_" + name
        self.steps = []
        self.rows = []
        self.settings = None

    def step(self, rule, command, result, *, other=(), reopen=False):
        rules = ("wire.body", "wire.frame", rule, *other)
        self.steps.append(Step(rules, {**command, "$db": "sensors"}, result, reopen_before=reopen))

    def finish(self):
        return History(self.name, tuple(self.steps))

    def create(self, fields, **options):
        require(self.settings is None, "fresh time series")
        config = {"timeseries": fields, **options}
        accepted = valid(config)
        if accepted:
            self.settings = config
        self.step("series.create" if accepted else "series.reject",
                  {"create": self.name, **config}, ok() if accepted else fail())

    def catalog(self):
        rows = []
        if self.settings:
            declared = self.settings["timeseries"]
            fields = {k: Number(v, True) if k in CUSTOM else v for k, v in declared.items()}
            if not set(CUSTOM).intersection(fields):
                fields.setdefault("granularity", IfPresent("seconds"))
                span = SPANS[declared.get("granularity", "seconds")]
                fields["bucketMaxSpanSeconds"] = IfPresent(Number(span, True))
            absent = () if "metaField" in fields else ("metaField",)
            options = {"timeseries": Contains(fields, absent)}
            if "expireAfterSeconds" in self.settings:
                seconds = self.settings["expireAfterSeconds"]
                options["expireAfterSeconds"] = IfPresent("off") if seconds == "off" else Number(seconds, True)
            missing = () if "expireAfterSeconds" in self.settings else ("expireAfterSeconds",)
            rows = [Contains({"name": self.name, "type": "timeseries", "options": Contains(options, missing)})]
        self.step("series.catalog", {"listCollections": 1, "filter": {"name": self.name}},
                  batch("sensors.$cmd.listCollections", rows))

    def default_indexes(self):
        fields = self.settings["timeseries"]
        rows = []
        if meta := fields.get("metaField"):
            def index(left, right):
                key = OrderedDocument({meta: Number(left, True), fields["timeField"]: Number(right, True)})
                return Contains({"name": Kind.NONEMPTY, "key": key, "unique": IfPresent(False)})
            rows = [OneOf(tuple(index(a, b) for a in (1, -1) for b in (1, -1)))]
        return rows

    def indexes(self):
        self.step("series.index", {"listIndexes": self.name}, batch("sensors." + self.name, self.default_indexes()))

    def insert(self, documents, *, ordered=True, journal=False):
        field = self.settings["timeseries"]["timeField"]
        command = {"insert": self.name, "documents": documents, "ordered": ordered}
        extra = ()
        if journal:
            command["writeConcern"] = {"w": 1, "j": True}
            extra = ("write.ack", "storage.journal")
        errors = []
        count = 0
        for i, row in enumerate(documents):
            require("_id" in row, "explicit identifier")
            if type(row.get(field)) is not Millis:
                errors.append(Contains({"index": Number(i, True), "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY}))
                if ordered:
                    break
            else:
                self.rows.append(row)
                count += 1
        n = Number(count, True)
        result = (Contains({"ok": Number(1), "n": n, "writeErrors": Bag(errors)}, ("writeConcernError",))
                  if errors else ok(n=n))
        self.step("series.insert", command, result, other=extra)

    def cursor_namespace(self, database="sensors"):
        return NamespaceIn(database, (self.name, "system.buckets." + self.name))

    def ordered(self):
        field = self.settings["timeseries"]["timeField"]
        require(len({row[field].value for row in self.rows}) == len(self.rows), "total timestamp order")
        return field, sorted(self.rows, key=lambda row: row[field].value)

    def find(self, *, reopen=False):
        field, rows = self.ordered()
        self.step("series.find", {"find": self.name, "filter": {}, "sort": {field: 1}},
                  batch(self.cursor_namespace(), rows), other=("storage.recover",) if reopen else (), reopen=reopen)

    def batches(self):
        field, rows = self.ordered()
        require(len(rows) == 3, "two batches of small measurements")
        first = {"id": Bind("measurement_cursor", Kind.LIVE_CURSOR),
                 "ns": Bind("measurement_ns", self.cursor_namespace()), "firstBatch": rows[:2]}
        self.step("series.cursor", {"find": self.name, "filter": {}, "sort": {field: 1}, "batchSize": 2},
                  ok(cursor=Contains(first)), other=("cursor.reply", "cursor.open", "series.find"))
        ns = Ref("measurement_ns")
        self.step("series.cursor", {"getMore": Ref("measurement_cursor", Kind.LIVE_CURSOR),
                  "collection": CollectionOf(ns, "sensors"), "batchSize": 2},
                  ok(cursor=Contains({"id": Long(0), "ns": ns, "nextBatch": rows[2:]})),
                  other=("cursor.reply", "cursor.more", "cursor.end"))

    def drop(self):
        require(self.settings is not None, "existing time series")
        self.step("series.drop", {"drop": self.name}, ok())
        self.settings = None
        self.rows = []


def duplicate_rows():
    return [{"_id": 1, "time": Millis(1552949630483), "meta": {"station": 4}, "temp": 12},
            {"_id": 1, "time": Millis(1552949630482), "meta": {"station": 4}, "temp": 14}]


def recovery():
    s = Series("recover")
    s.create({**META, "granularity": "minutes"})
    s.insert(duplicate_rows(), journal=True)
    s.find(reopen=True)
    s.catalog()
    s.indexes()
    s.insert([{"_id": 1, "time": Millis(1552949630484), "temp": 10}])
    s.find()
    return s.finish()


def histories():
    s = Series("batches")
    s.create(META)
    s.insert(batch_input())
    s.batches()
    yield s.finish()
    for name, fields, options in (
            ("basic", DEFAULT, {}),
            ("station", {**META, "granularity": "seconds"}, {}),
            ("weather", {"timeField": "timestamp", "metaField": "data", "granularity": "hours"},
             {"expireAfterSeconds": 86400}),
            ("custom", {**DEFAULT, **CUSTOM}, {}),
            ("short", {**META, **dict.fromkeys(CUSTOM, 1)}, {}),
            ("long", {**META, **dict.fromkeys(CUSTOM, 31536000)}, {})):
        s = Series(name)
        s.create(fields, **options)
        s.catalog()
        s.indexes()
        yield s.finish()
    for name, changes in (
            ("no_date", {}), ("reserved", {**DEFAULT, "metaField": "_id"}),
            ("same", {**DEFAULT, "metaField": "time"}),
            ("unit", {**DEFAULT, "granularity": "days"}),
            ("conflict", {**DEFAULT, **CUSTOM, "granularity": "seconds"}),
            ("span", {**DEFAULT, "bucketMaxSpanSeconds": 3600}),
            ("rounding", {**DEFAULT, "bucketRoundingSeconds": 3600}),
            ("unequal", {**DEFAULT, **CUSTOM, "bucketRoundingSeconds": 60}),
            ("zero", {**DEFAULT, **dict.fromkeys(CUSTOM, 0)}),
            ("too_long", {**DEFAULT, **dict.fromkeys(CUSTOM, 31536001)}),
            ("capped", DEFAULT)):
        s = Series("invalid_" + name)
        s.create(changes, **({"capped": True, "size": 65536} if name == "capped" else {}))
        require(s.settings is None, "negative creation case")
        s.catalog()
        yield s.finish()
    for ordered in (False, True):
        s = Series("ordered" if ordered else "unordered")
        s.create(META)
        first, last = duplicate_rows()
        s.insert([first, {"_id": 2}, {"_id": 3, "time": "2019-01-01"}, {"_id": 4, "time": None}, last],
                 ordered=ordered)
        s.find()
        yield s.finish()
    s = Series("reuse")
    s.create(META)
    s.insert(duplicate_rows())
    s.find()
    s.drop()
    s.catalog()
    s.create({**DEFAULT, **CUSTOM})
    s.find()
    yield s.finish()

def drain(c, s, documents):
    require(c.collection == s.name and len(documents) == 3 and not s.rows, "new series for driver batches")
    s.insert(documents)
    field, rows = s.ordered()
    require(len(rows) == 3, "three accepted measurements")
    c.call("insert_many", {"documents": documents}, ("client.batch",),
           [{"insert": s.name, "documents": documents, "ordered": True}],
           reply=Contains({"insertedCount": 3}))
    # Bind only the two callback values needed to check the driver's next
    # command. The drained rows still come from the measurement model.
    ns = Ref("measurement_ns")
    batches = [Contains({"id": Bind("measurement_cursor", Kind.LIVE_CURSOR),
                         "ns": Bind(ns.name, s.cursor_namespace("contract")), "count": 2}),
               Contains({"id": Long(0), "ns": ns, "count": 1})]
    opts = {"sort": {field: 1}, "batchSize": 2}
    req = {"api": "mongoc_collection_find_with_opts", "collection": s.name,
           "filter": {}, "opts": opts, "observeCursor": True}
    events = [event({"find": s.name, "filter": {}, **opts, "batchSize": Number(2, True)}),
              event({"getMore": Ref("measurement_cursor", Kind.LIVE_CURSOR),
                     "collection": CollectionOf(ns, "contract"), "batchSize": Long(2)})]
    result = Contains({"batches": batches, "events": events, "success": True, "rows": rows}, ("error",))
    c.calls.append(Call(("client.series_cursor", "client.more", "client.monitor"), "find", req, result))
    return c.finish()


def client_batches():
    s = Series("cursor_call")
    s.create(META)
    c = CatalogClient(s.name)
    c.collection = s.name
    c.record("database_create_collection", "client.series_create", {"create": s.name, **s.settings},
             args={"opts": s.settings}, name=s.name)
    return drain(c, s, batch_input())


def decoded(rows):
    return [{"_id": row["_id"], "time": Millis(int(row["time"]["$date"]["$numberLong"]))} for row in rows]


def clients(vectors):
    require([row["case"] for row in vectors] == [0, 1, 2], "three time series cases")
    for row in vectors:
        c = CatalogClient("series_" + str(row["case"]))
        name, options = c.collection, row["options"]
        require(valid(options), "invalid time series fixture")
        # Empty initialData is a real collection. The unified test drops it.
        c.record("database_create_collection", "client.series_create", {"create": name}, name=name)
        c.record("collection_drop_with_opts", "client.series_drop", {"drop": name})
        c.record("database_create_collection", "client.series_create", {"create": name, **options},
                 args={"opts": options}, name=name)
        c.record("database_has_collection", "client.series_exists",
                 {"listCollections": 1, "filter": {"name": name}},
                 exists=True, errorCode=0, errorDomain=0, errorMessage="")
        if row["documents"]:
            docs, rows = decoded(row["documents"]), decoded(row["result"])
            require(len(docs) == 2 and docs[0]["_id"] == docs[1]["_id"]
                    and docs[0]["time"] != docs[1]["time"]
                    and sorted(docs, key=lambda d: d["time"].value) == rows, "driver date vector")
            c.call("insert_many", {"documents": docs}, ("client.series_write",),
                   [{"insert": name, "documents": docs, "ordered": True}],
                   reply=Contains({"insertedCount": len(docs)}))
            c.call("find_with_opts", {"filter": {}, "opts": {"sort": {"time": 1}}}, ("client.series_read",),
                   [{"find": name, "filter": {}, "sort": {"time": 1}}], rows=rows)
        yield replace(c.finish(), profile=DRIVER) if row["documents"] else c.finish()
