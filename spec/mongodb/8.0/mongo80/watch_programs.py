"""Small published change-stream programs on an isolated replica member."""

from dataclasses import replace

from . import streams
from .client import Client
from .stream_client import WatchClient
from .terms import Contains, Kind, ok, require


PREFIX = "change_streams/unified/change-streams"
BASE = ""
CLOCK = "-clusterTime"
INDEX = {BASE: (1, 3, 4, 7, 8, 9, 10, 12, 23), CLOCK: (0,)}
COMMENT = "client.watch_comment"
PROJECT = "client.watch_projection"
TIME = "client.watch_times"
RULES = frozenset((COMMENT, PROJECT, TIME))


def project(spec, namespace):
    """Inclusion, renaming and one level of computed namespace fields."""
    require(type(spec) is dict and spec and set(spec) <= {
        "operationType", "optype", "ns", "ns.viewOn", "newField"} and not {"ns", "ns.viewOn"} <= set(spec),
        "unambiguous insert projection")
    doc = {"_id": Kind.TOKEN}
    original = {"ns": namespace, "operationType": "insert"}
    paths = {"$operationType": "insert", "$ns.db": namespace["db"], "$ns.coll": namespace["coll"]}

    def expression(value):
        require(type(value) is str and (not value.startswith("$") or value in paths),
                "projected constant or known field reference")
        return paths.get(value, value)

    for key, item in spec.items():
        if type(item) is int and item == 1:
            require(key in original, "included field must be present")
            doc[key] = original[key]
        elif key == "ns.viewOn":
            doc["ns"] = {"viewOn": expression(item)}
        elif key == "ns" and type(item) is dict:
            require(item and set(item) <= {"db", "coll", "viewOn"}, "namespace fields")
            doc[key] = {k: expression(v) for k, v in item.items()}
        else:
            doc[key] = expression(item)
    return doc


class Program(WatchClient):
    def __init__(self, row, *, seed_collection=True):
        family = row["suite"].lstrip("-").lower() or "base"
        super().__init__(f"published_{family}_{row['testIndex']}", seed=None)
        self.comment = None
        self.offsets = []
        if seed_collection:
            cmd = {"create": self.collection}
            Client.call(self, "write_command_with_opts", {"command": cmd}, ("client.write_command",), [cmd], reply=ok())

    def command(self, cmd, absent=()):
        if self.comment is not None and next(iter(cmd)) in ("aggregate", "getMore"):
            cmd = {**cmd, "comment": self.comment}
        return super().command(cmd, absent)

    def open(self, options):
        require(set(options) in ({"pipeline"}, {"pipeline", "comment"}), "reviewed watch options")
        self.comment = options.get("comment")
        if "comment" in options:
            require(type(self.comment) in (str, dict), "BSON string or document comment")
        pipeline = options["pipeline"]
        require(type(pipeline) is list and (not pipeline or len(pipeline) == 1 and set(pipeline[0]) == {"$project"}),
                "one projected document")
        offset = len(self.calls)
        self.watch(pipeline)
        self.offsets.append(offset)
        if self.comment is not None:
            call = self.calls[offset]
            opts = {**call.request["opts"], "comment": self.comment}
            self.calls[offset] = replace(call, rules=(*call.rules, COMMENT), request={**call.request, "opts": opts})

    def deliver(self, options, doc):
        require(type(doc.get("_id")) is int, "explicit integer insert")
        self.offsets.append(len(self.calls))
        self.insert([doc])
        self.offsets.append(len(self.calls))
        ns = {"db": "contract", "coll": self.collection}
        if options["pipeline"]:
            result = project(options["pipeline"][0]["$project"], ns)
            rules = (PROJECT,)
        else:
            change = streams.Change("insert", doc["_id"], None, doc)
            result = streams.event(change, ns, Kind.TOKEN, Kind.LOGICAL_TIME)
            result = replace(result, fields={**result.fields, "ns": ns})
            rules = (TIME,)
        if self.comment is not None:
            rules += (COMMENT,)
        self.receive(result, rules)


def compile_program(row):
    require(set(row) == {"testIndex", "suite", "steps"} and type(row["testIndex"]) is int
            and row["testIndex"] in INDEX.get(row["suite"], ()), "published change-stream program")
    steps = row["steps"]
    require(steps and all(set(s) == {"name", "arguments"} for s in steps) and
            [s["name"] for s in steps] in (["createChangeStream"], ["createChangeStream", "insertOne",
                                                                     "iterateUntilDocumentOrError"]),
            "one open and an optional insert and iteration")
    c = Program(row)
    args = steps[0]["arguments"]
    c.open(args)
    if len(steps) == 3:
        require(set(steps[1]["arguments"]) == {"document"} and steps[2]["arguments"] == {},
                "insert document and next without options")
        c.deliver(args, steps[1]["arguments"]["document"])
    else:
        require("comment" in args and not args["pipeline"], "observed open only")
    return c.finish(), c.offsets
