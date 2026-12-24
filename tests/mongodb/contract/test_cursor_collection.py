from dataclasses import replace
import unittest
from unittest.mock import patch

import bsoncodec
import driver
from mongo80 import cursor_collection, idl_callbacks, idl_inputs, stable_client
from mongo80.terms import Binary, CollectionOf, Kind, Long, NamespaceIn, Ref, Violation, resolve
import sources


class CollectionNames(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.types = {row["symbol"]: row for row in sources.rows("declarations") if "command" not in row}

    def form(self, value, scope=None):
        field = {"type": "string", "validator": {"callback": idl_callbacks.GET_MORE}}
        return idl_inputs.domain(field, value, self.types, scope or {})

    def test_check_is_limited_to_name_forms(self):
        F = idl_inputs.Form
        for name in ("alpha", "_id_1", "west-east", "$cmd.listCollections", "$cmd.bulkWrite",
                     cursor_collection.WRONG):
            self.assertIs(self.form(name), F.CHECKED)
        for value in ("", "a\x00b", Binary(b"x"), False):
            self.assertIs(self.form(value), F.OUTSIDE)
        for name in ("$cmd.unknown", "system.users", "a.b", Ref("name", Kind.STRING)):
            self.assertIs(self.form(name), F.CUSTOM)

    def test_driver_defers_both_continuations_until_the_id_is_known(self):
        with patch.object(driver, "_live_calls", side_effect=lambda binary, uri, plan, send: send):
            for plan in stable_client.ordinary(cursor_collection.histories(driver=True)):
                bindings = {}
                send = driver.live_cursor_command(None, 22051, plan, bindings)
                for i in (2, 3):
                    with self.assertRaises(Violation):
                        send(i)
                handle = Long(2**40 + 7)
                bindings[plan.steps[2].request["command"]["getMore"].name] = handle
                for i in (2, 3):
                    doc = bsoncodec.decode(send(i))["command"]
                    self.assertIs(type(doc["getMore"]), Long)
                    self.assertEqual(doc, {**plan.steps[i].request["command"], "getMore": handle})
                with self.assertRaisesRegex(ValueError, "registered cursor command"):
                    driver.live_cursor_command(None, 22051, replace(plan, steps=plan.steps[:-1]), {})

    def test_bound_namespace_must_belong_to_this_database(self):
        F = idl_inputs.Form
        name = CollectionOf(Ref("ns"), "db")
        for scope in ({}, {"ns": Kind.NONEMPTY}, {"ns": NamespaceIn("db2")}):
            self.assertIs(self.form(name, scope), F.CUSTOM)
        self.assertIs(self.form(name, {"ns": NamespaceIn("db")}), F.CHECKED)
        self.assertEqual(resolve(name, {"ns": "db.nested.name"}), "nested.name")
        for ns in ("db.", "dbx.alpha", "db.a\x00b"):
            with self.assertRaises(Violation):
                resolve(name, {"ns": ns})

    def test_only_the_collection_changes_and_the_cursor_is_drained(self):
        wrong, empty = cursor_collection.histories(driver=False)
        for plan, name, code in ((wrong, cursor_collection.WRONG, 13), (empty, "", Kind.POSITIVE)):
            setup, find, rejected, resumed = plan.steps
            self.assertEqual(rejected.request, {**resumed.request, "collection": name})
            first = find.expect.fields["cursor"].fields
            self.assertEqual(rejected.request["getMore"], Ref(first["id"].name))
            self.assertEqual(rejected.expect.fields["code"], code)
            self.assertIn("cursor", rejected.expect.absent)
            last = resumed.expect.fields["cursor"].fields
            self.assertEqual(len(first["firstBatch"]), 2)
            self.assertEqual(first["firstBatch"] + last["nextBatch"], setup.request["documents"])
            self.assertEqual((first["ns"], Long(0)), (last["ns"], last["id"]))
            self.assertIs(type(last["id"]), Long)
            self.assertFalse(cursor_collection.independent(plan, 2))
            self.assertTrue(cursor_collection.independent(plan, 3))
