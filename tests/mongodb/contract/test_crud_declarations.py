from copy import deepcopy
import unittest

import crud_declarations as declarations
import sources
from mongo80 import crud_surface as surface
from mongo80.terms import Long, Unsupported


class CrudTypes(unittest.TestCase):
    def test_every_typescript_block_member_must_parse_and_belong_to_a_type(self):
        def extract(body):
            return list(declarations.parse(declarations.BULK, "```typescript\n" + body + "\n```"))

        good = "class Options {\n/** MUST be omitted on release. */\na: Optional<Map<Index, WriteError>>;\n}"
        field, = extract(good)[0]["members"]
        self.assertEqual(field, {"name": "a", "kind": "field", "line": 4, "optional": True,
                                 "first": 3, "modalLines": [3], "type": "Map<Index, WriteError>"})
        for broken in ("other: Boolean;", good.replace(";", ""), good[:-1], good[:-1] + "a: Boolean;\n}",
                       good.replace("Map<", "Map><<"), good.replace("WriteError", "WriteError<"),
                       good + "\n// MUST", good.replace("*/", ""), good.replace("a:", "a():")):
            with self.subTest(broken=broken), self.assertRaises(ValueError):
                extract(broken)
        with self.assertRaises(ValueError):
            list(declarations.blocks(declarations.SOURCE, good))

    def test_declarations_and_variants_bind_to_the_pinned_public_headers(self):
        types = sources.rows("crud_declarations")
        symbols = sources.rows("functions")
        bindings = declarations.bind(types, symbols)
        self.assertEqual(bindings, sources.rows("crud_bindings"))
        forms = [r for r in types if r["name"] == "BulkWriteResult"]
        self.assertCountEqual((r.get("variant") for r in forms), [None, "embedded", "individual"])
        self.assertEqual({r["name"] for r in types if r["kind"] == "enum"}, {"CursorType", "ReturnDocument"})
        self.assertEqual(len([r for r in bindings if "deprecated" in r]), 1)
        self.assertEqual([r["operation"] for r in bindings if "deprecated" in r], ["count"])
        with self.assertRaises(ValueError):
            declarations.bind(types, [r for r in symbols if r["name"] != "mongoc_cursor_next"])
        with self.assertRaises(Unsupported):
            surface.index(bindings + bindings[-1:])
        mutated = deepcopy(types)
        next(r for r in mutated if r["name"] == "FindOneOptions")["remove"].append("noSuchField")
        with self.assertRaises(ValueError):
            declarations.bind(mutated, symbols)

    def test_the_report_counts_declarations_separately_from_final_calls(self):
        data = declarations.summarize(sources.rows("crud_declarations"), sources.rows("crud_bindings"),
                                      sources.rows("crud_programs"))
        self.assertEqual((data["declarations"], data["programs"], data["modalLines"]), (56, 109, 102))
        self.assertEqual(data["members"], {"method": 20, "field": 236, "constant": 5})
        self.assertEqual(data["options"], {surface.DEPRECATED: 6, surface.PUBLIC: 177, surface.NEWER: 26,
                                           surface.EXCLUDED: 1, surface.REJECT: 1})
        self.assertEqual(sum(r["model"] for r in data["bindings"]), 12)
        self.assertEqual(sum(bool(r["examples"]) for r in data["bindings"]), 20)
        self.assertEqual(sum(r["examples"] for r in data["bindings"]), 180)
        self.assertEqual(sum(len(r["submitted"]) for r in data["bindings"]), 60)
        rows = list(declarations.markdown(data))
        self.assertEqual(sum(r.startswith("| [") for r in rows), 32)
        self.assertTrue(any("mongoc_cursor_next" in r and "Collection.findOne" in r for r in rows))


class CrudArguments(unittest.TestCase):
    def setUp(self):
        self.table = surface.index(sources.rows("crud_bindings"))

    def call(self, name, **kwargs):
        return surface.final_call(self.table, {"steps": [{"name": name, "arguments": kwargs}]})

    def test_find_one_omits_four_fields_and_rejects_later_server_options(self):
        self.assertEqual(self.call("findOne", filter={}, sort={"a": 1}), [("Collection.findOne", ["sort"])])
        for key, value in (("batchSize", 1), ("limit", Long(2)), ("noCursorTimeout", False),
                           ("cursorType", "NON_TAILABLE")):
            self.call("find", filter={}, **{key: value})
            with self.assertRaises(Unsupported):
                self.call("findOne", filter={}, **{key: value})
        for kwargs in ({"querySettings": {}}, {"rawData": False}, {"cursorType": "TAIL"},
                       {"batchSize": 1 << 31}, {"limit": True}, {"limit": -(1 << 63) - 1}):
            with self.assertRaises(Unsupported):
                self.call("find", filter={}, **kwargs)
        self.call("find", filter={}, limit=(1 << 63) - 1, batchSize=-(1 << 31))
        with self.assertRaises(Unsupported):
            self.call("find")

    def test_model_receivers_cannot_exchange_namespaces_or_options(self):
        request = {"updateOne": {"filter": {}, "update": [{"$set": {"x": 1}}], "sort": {"x": 1}}}
        client = deepcopy(request)
        client["updateOne"]["namespace"] = "db.a.b"
        self.assertEqual(self.call("bulkWrite", requests=[request])[-1],
                         ("Collection.WriteModel.updateOne", ["sort"]))
        self.assertEqual(self.call("clientBulkWrite", models=[client], verboseResults=True)[-1],
                         ("MongoClient.WriteModel.updateOne", ["sort"]))
        self.call("updateOne", **request["updateOne"])
        with self.assertRaises(Unsupported):
            self.call("updateMany", **request["updateOne"])
        for operation, kwargs in (("bulkWrite", {"requests": [client]}),
                                  ("clientBulkWrite", {"models": [request]}),
                                  ("bulkWrite", {"requests": [request], "verboseResults": True}),
                                  ("bulkWrite", {"requests": []}), ("insertMany", {"documents": []}),
                                  ("insertMany", {"documents": [{}], "ordered": 1})):
            with self.assertRaises(Unsupported):
                self.call(operation, **kwargs)

    def test_ordered_is_defaulted_on_both_styles_of_bulk_write(self):
        for key in ("Collection.bulkWrite", "Collection.insertMany", "MongoClient.bulkWrite"):
            option, = [f for f in self.table[key]["options"] if f["name"] == "ordered"]
            self.assertIs(option["default"], True)
            self.assertEqual(option["optional"], key.startswith("MongoClient."))
