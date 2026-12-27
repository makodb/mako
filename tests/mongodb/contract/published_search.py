"""Published search index helpers on a self-managed replica."""

from pathlib import PurePosixPath

from examples import implies
from mongo80 import search_indexes as search
from mongo80.terms import TextIncludes


def from_example(example):
    op = example["operation"]
    args = example["arguments"]
    if op in ("createSearchIndex", "createSearchIndexes"):
        indexes = [args["model"]] if op == "createSearchIndex" else args["models"]
        return {"createSearchIndexes": "collection0", "indexes": indexes}
    if op in ("dropSearchIndex", "updateSearchIndex"):
        return {op: "collection0", **args}
    if op != "listSearchIndexes":
        raise ValueError(op)
    spec = {"name": args["name"]} if "name" in args else {}
    return {"aggregate": "collection0", "pipeline": [{"$listSearchIndexes": spec}],
            "cursor": args.get("aggregationOptions", {})}


def link(rows):
    requests = list(search.requests("collection0"))
    plans = list(search.clients())
    covered, explicit = set(), set()
    for row in rows:
        op, args = row["operation"], row["arguments"]
        if op in ("createSearchIndex", "createSearchIndexes"):
            allowed = {"model"} if op == "createSearchIndex" else {"models"}
            if set(args) != allowed:
                raise ValueError("unreviewed create search arguments")
        if op == "listSearchIndexes" and set(args) - {"name", "aggregationOptions"}:
            raise ValueError("unreviewed search listing arguments")
        body = from_example(row)
        i = requests.index(body)
        covered.add(i)
        event = dict(row["event"])
        if event.pop("$db", "database0") != "database0":
            raise ValueError("wrong search database")
        if "aggregate" in event:
            event.setdefault("cursor", {})
        if body != event:
            raise ValueError("published command differs from search inputs")
        plan = plans[i]
        step = plan.steps[1]
        expected = step.expect.fields
        started, = expected["events"]
        if (plan.profile != "replica" or started["name"] != next(iter(body))
                or started["database"] != "contract" or expected["success"] is not False
                or row["error"]["isError"] is not True):
            raise ValueError("unreviewed search profile or result")
        private = step.request["collection"]
        body[started["name"]] = private
        implies({**body, "$db": "contract"}, started["command"], plan.name)
        if "aggregate" in body:
            if (step.request["api"] != "mongoc_collection_aggregate" or step.request["pipeline"] != body["pipeline"]
                    or step.request["opts"] != body["cursor"] or expected["rows"] != []):
                raise ValueError("unreviewed search cursor")
        elif step.request["api"] != "mongoc_collection_command_simple" or step.request["command"] != body:
            raise ValueError("unreviewed search command")
        assertions = ["commandEvents", "error"]
        if "errorContains" in row["error"]:
            text = row["error"]["errorContains"]
            if not text or expected["error"].fields["message"] != TextIncludes((text,)):
                raise ValueError("inconsistent search error requirement")
            assertions.append("errorContains")
            explicit.add(i)
        yield {"suite": "index-management/" + PurePosixPath(row["file"]).stem, "testIndex": row["position"],
               "status": "checked", "history": plan.name, "assertions": assertions}
    if covered != set(range(len(requests))) or covered != explicit:
        raise ValueError("missing search error evidence")
