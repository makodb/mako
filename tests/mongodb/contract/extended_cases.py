"""Read the pinned Extended JSON examples and inspect the C parser and renderer outputs."""

from dataclasses import replace
import json
import re

import bsoncodec
from mongo80 import bson_corpus, extended_json as model
from mongo80.terms import Binary, require, same_pattern


def examples(docs):
    lines = docs[model.SOURCE].splitlines()
    declaration = lines[339]
    decimal, = re.findall(r"bson.Binary\(b'123', (\d+)\)", declaration)
    example = json.loads("\n".join(lines[364:457]))
    printed = example["BinaryUserDefined"]["$binary"]["subType"]
    require((int(decimal), int(printed, 16)) == (80, 128), "review binary example subtype")
    require(same_pattern(list(example.items()), list(model.form(128).items())), "review canonical conversion example")
    require("1970-01-01T00:00:00.000Z" in lines[472], "review relaxed date example")
    return [{"source": model.SOURCE, "line": 340, "radix": 10, "spelling": decimal,
             "subtype": int(decimal), "history": "bson-ejson-subtype-decimal"},
            {"source": model.SOURCE, "line": 391, "radix": 16, "spelling": printed,
             "subtype": int(printed, 16), "history": "bson-ejson-subtype-hexadecimal"}]


def prepare(plan):
    def render(step):
        if "renderDocument" not in step.request:
            return step
        req = dict(step.request)
        source = bsoncodec.encode(req.pop("renderDocument"))
        return replace(step, request={**req, "source": Binary(source)})

    return replace(plan, steps=tuple(render(step) for step in plan.steps))


def reference_keys(doc):
    reference = doc.get("link")
    return list(reference) if type(reference) is dict else None


def project(req, row):
    value = row["value"]
    if req.get("inspectDocument") and value["accepted"]:
        doc = bsoncodec.decode(value["document"].data)
        row["value"] = {"accepted": True, "document": doc, "keys": list(doc)}
        if req.get("inspectReference"):
            row["value"]["referenceKeys"] = reference_keys(doc)
    elif "renderDocument" in req:
        # Equivalent decimal spellings may round to the same finite double.
        # Keep the type wrapper and its string requirement; reject duplicate keys.
        normalized = bson_corpus.json_value(value)
        for key, item in normalized["object"]:
            if key == "Double" and type(item) is dict and "object" in item:
                for field in item["object"]:
                    if field[0] == "$numberDouble" and type(field[1]) is str:
                        field[1] = repr(float(field[1]))
        doc = json.loads(value)
        row["value"] = {"json": normalized, "keys": list(doc)}
        if req.get("inspectReference"):
            row["value"]["referenceKeys"] = reference_keys(doc)
    elif req.get("inspectDepth"):
        depth = 1
        doc = json.loads(value)
        while type(doc) is dict and list(doc) == ["x"]:
            depth += 1
            doc = doc["x"]
        row["value"] = depth if doc == {} else None
