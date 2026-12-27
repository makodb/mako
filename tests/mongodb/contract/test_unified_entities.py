import unittest

import sources
import unified
import unified_entities as entities


def fields(*keys):
    return {"additionalProperties": False, "required": list(keys), "properties": dict.fromkeys(keys)}


TAGS = {"client": fields("id"), "database": fields("id", "client", "databaseName"),
        "session": fields("id", "client"), "thread": fields("id")}
DEFS = {"entity": {"additionalProperties": False, "properties": TAGS}}
CLIENT = {"client": {"id": "c"}}
DATABASE = {"database": {"id": "db", "client": "c", "databaseName": "example"}}
SESSION = {"session": {"id": "s", "client": "c"}}


def inspect(declared, *operations, **test):
    locations = [(f"/operations/{i}", op) for i, op in enumerate(operations)]
    return entities.inspect({"createEntities": list(declared)}, test, locations, DEFS)


class UnifiedEntities(unittest.TestCase):
    def test_reviewed_release_sites_are_conditional_and_preserve_receivers(self):
        cases = sources.rows("unified")
        self.assertEqual(sum(p["entityCount"] for p in cases), 7850)
        self.assertEqual(sum(p.get("entityMatches", 0) for p in cases), 142)
        sites = []
        for row in cases:
            for loc in row.get("receiverDifferences", []):
                self.assertEqual(row["gate"], "conditional")
                self.assertNotIn("history", row)
                self.assertEqual(loc["expected"], "testRunner")
                self.assertEqual(row["operations"][int(loc["path"].split("/")[2])], loc["operation"])
                sites.append((row["suite"].split("/")[-1], row["testIndex"], loc["operation"], loc["type"]))
        long_name = "fle2v2-validatorAndPartialFieldExpression.json"
        self.assertCountEqual(sites, [("fle2v2-CreateCollection.json", 2, "assertIndexNotExists", "database"),
                                      (long_name, 0, "assertCollectionExists", "collection"),
                                      (long_name, 4, "assertIndexExists", "collection")])

    def test_unique_typed_names_resolve_in_declaration_order(self):
        data = CLIENT, DATABASE, SESSION
        for invalid in ((DATABASE, CLIENT), (*data, CLIENT), ({"client": {"id": "testRunner"}},),
                        ({**CLIENT, **DATABASE},), ({"future": {"id": "x"}},)):
            with self.assertRaises(ValueError):
                inspect(invalid)
        session = {"object": "testRunner", "name": "createEntities", "arguments": {"entities": [SESSION]}}
        use = {"object": "db", "name": "aggregate", "arguments": {"session": "s"}}
        for base, actions in ((data, [session]), ((CLIENT, DATABASE), [use, session]),
                              (data, [{**use, "object": "s"}]), (data, [{**use, "arguments": {"session": "c"}}])):
            with self.assertRaises(ValueError):
                inspect(base, *actions)
        self.assertEqual(inspect((CLIENT, DATABASE), session, use), {"entityCount": 3})

    def test_matches_are_typed_and_cannot_use_future_results(self):
        save = {"name": "getSnapshotTime", "object": "s", "saveResultAsEntity": "t"}
        refs = [{"a": {"$$sessionLsid": "s"}}, {"b": {"$$matchesEntity": "t"}}]
        events = [{"client": "c", "events": refs}]
        data = CLIENT, SESSION
        self.assertEqual(inspect(data, save, expectEvents=events), {"entityCount": 3, "entityMatches": 2})
        for actions in ([], [save, save], [{**save, "expectResult": refs}],
                        [{**save, "name": "endSession"}]):
            with self.assertRaises(ValueError):
                inspect(data, *actions, expectEvents=events)
        for bad in ({"$$sessionLsid": "c"}, {"$$matchesEntity": "c"}):
            with self.assertRaises(ValueError):
                inspect(data, outcome=[bad])
        with self.assertRaises(ValueError):
            inspect(data, expectLogMessages=[{"client": "s", "messages": []}])

    def test_incompatible_instructions_and_requirements(self):
        spec = fields("name", "object")
        spec["allOf"] = [{"not": {"required": ["ignoreResultAndError", "expectError"]}}]
        spec["properties"].update(ignoreResultAndError={}, expectError={})
        for bad in ({"ignoreResultAndError": False, "expectError": {}}, {"ignoreResultAndError": 1}):
            with self.assertRaises(ValueError):
                list(unified.operations([{"object": "c", "name": "close", **bad}], spec))
        for req in ({"csfle": {}}, {"csfle": {"minLibmongocryptVersion": True}},
                    {"csfle": {"unknown": "1.0"}}, {"serverParameters": {}}):
            with self.assertRaises(ValueError):
                unified.project_requirement(req)
