import unittest

import contract
from mongo80.catalog_client import index_name
from mongo80.terms import Long, Unsupported, Violation, check


class CatalogClientTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.calls = {p.name: p.steps for p in contract.compile_plans("index-options")}

    def test_local_names_keep_key_order_and_no_events(self):
        calls = self.calls["driver-index_names"]
        for c, name in zip(calls, ("x_1", "first_1_second_-1", "a_b_-1_c_1"), strict=True):
            self.assertIsNone(c.command)
            check(c.expect, {"success": True, "events": [], "name": name}, {})
        self.assertEqual(index_name({"b": Long(-1), "a": 1}), "b_-1_a_1")
        for option in ({}, {"x": True}, {"x": 0}, {"x": "hashed"}):
            with self.assertRaises(Unsupported):
                index_name(option)

    def test_missing_collection_is_distinct_from_a_driver_error(self):
        calls = self.calls["driver-index_helpers"]
        presence = [c for c in calls if c.request["api"] == "mongoc_database_has_collection"]
        self.assertEqual([c.expect.fields["exists"] for c in presence], [False, True, False])
        for call in presence:
            self.assertEqual(call.expect.fields["errorCode"], 0)
            self.assertEqual(call.expect.fields["errorMessage"], "")
        missing = [c for c in calls if "client.index_absent" in c.rules]
        self.assertEqual(len(missing), 2)
        for call in missing:
            self.assertEqual(call.expect.fields["rows"], [])
            self.assertIn("error", call.expect.absent)
            self.assertTrue(call.expect.fields["success"])

    def test_index_models_default_name_and_preserve_enabled_options(self):
        calls = self.calls["driver-index_helpers"]
        [build] = [c for c in calls if c.command == "createIndexes"]
        self.assertNotIn("name", build.request["models"][0]["options"])
        [event] = build.expect.fields["events"]
        specs = event["command"].fields["indexes"]
        self.assertEqual(specs, [{"key": {"x": 1}, "unique": True, "name": "x_1"},
                                 {"key": {"y": -1}, "hidden": True, "name": "by_y"}])
        [before, after, dropped] = [c.expect.fields["rows"] for c in calls if "client.index_list" in c.rules]
        primary = {"name": "_id_", "key": {"_id": 1}}
        check(before, [primary], {})
        check(after, [*specs, primary], {})
        check(dropped, [specs[1], primary], {})
        with self.assertRaises(Violation):
            check(dropped, [specs[1], {**primary, "ns": "test.old"}], {})

    def test_enumeration_separates_arrays_cursors_and_databases(self):
        for name, command, db in (("index_helpers", "listCollections", "contract"),
                                  ("database_helpers", "listDatabases", "admin")):
            calls = self.calls["driver-" + name]
            names = [c for c in calls if c.command == command and "names" in c.expect.fields]
            self.assertTrue(any(c.expect.fields["names"] for c in names))
            self.assertTrue(any(not c.expect.fields["names"] for c in names))
            for c in names:
                self.assertNotIn("nameOnly", c.request["opts"])
                [event] = c.expect.fields["events"]
                self.assertEqual(event["database"], db)
                self.assertTrue(event["command"].fields["nameOnly"])
                self.assertNotIn("rows", c.expect.fields)
