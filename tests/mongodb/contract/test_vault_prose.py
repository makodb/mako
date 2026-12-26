import unittest

from mongo80 import queryable, vault_prose
from mongo80 import qe_prose_equality as example
from mongo80.terms import Binary, Kind, Long, Ref, Violation, check
import sources


class EncryptionExamples(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.vault = vault_prose.histories(sources.rows("vault_prose"))
        cls.query = example.histories(sources.rows("qe_inputs"))

    def test_example_bytes(self):
        plan = self.vault[0]
        insert = next(s for s in plan.steps if s.command == "insert" and vault_prose.CUSTOM in s.rules)
        doc, = insert.request["command"]["documents"]
        self.assertEqual(doc["_id"], Binary(bytes(16), 4))
        self.assertIsInstance(doc["keyMaterial"], Ref)
        op, = (s for s in plan.steps if s.request["api"] == "mongoc_client_encryption_encrypt")
        self.assertEqual(op.request["value"], "test")
        expected = op.expect.fields["value"]
        self.assertEqual((expected.subtype, len(expected.data)), (6, 82))
        with self.assertRaises(Violation):
            check(expected, Binary(expected.data, 0), {})

    def test_alias_collisions(self):
        create, assign = self.vault[1:3]
        for plan, conflicts, repeats in ((create, 2, 0), (assign, 1, 2)):
            commands = [s for s in plan.steps if vault_prose.CONFLICT in s.rules]
            self.assertEqual(len(commands), conflicts)
            for s in commands:
                self.assertEqual(s.expect.fields["error"], 11000)
                self.assertFalse(s.expect.fields["success"])
            self.assertEqual(sum(vault_prose.REPEAT in s.rules for s in plan.steps), repeats)
            self.assertEqual(plan.steps[-2].command, "find")

    def test_two_namespaces_and_fresh_payloads(self):
        for i, plan in enumerate(self.query, 1):
            schemas = [s.request["opts"]["encryptedFields"] for s in plan.steps
                       if s.request["api"] == "mongoc_database_create_collection"]
            self.assertEqual(schemas, [example.schema(0), example.schema(10)])
            self.assertEqual(len([s for s in plan.steps if example.ROUND_TRIP in s.rules]), int(i in (4, 5)))
            stores = [s for s in plan.steps if example.STORE in s.rules]
            self.assertEqual(len(stores), (1, 10, 1, 0, 0)[i-1])
            self.assertEqual(len([s for s in plan.steps if example.FIND in s.rules]), int(i < 4))
            if i == 2:
                payloads = [s.request["document"][queryable.INDEXED] for s in stores]
                self.assertEqual(payloads, [Ref("insertPayload" + str(n), Kind.ENCRYPTED) for n in range(10)])
                factors = [s.request["contention"] for s in plan.steps if "contention" in s.request]
                self.assertEqual(factors, [Long(10), Long(10)])
                self.assertTrue(all(s.request["collection"] == example.TEN for s in stores))
            if i == 3:
                self.assertEqual(stores[0].request["document"]["_id"], 1)

    def test_rewrap_versions_and_feature_availability(self):
        from mongo80.terms import Unsupported
        check_version = vault_prose.rewrap_policy
        for version in ((1, 5, 0), (1, 5, 1)):
            self.assertEqual(check_version(version, c_driver=False), "method-error")
            self.assertEqual(check_version(version, c_driver=True), "feature-unavailable")
        for version in ((1, 5, 2), (1, 20, 99)):
            self.assertEqual(check_version(version, c_driver=False), "no-version-objection")
            self.assertEqual(check_version(version, c_driver=True), "feature-unavailable")
        self.assertEqual(check_version((1, 21, 0), c_driver=True), "no-version-objection")
        for version in ((), (1, 5, True), (-1, 0, 1), "1.5.0"):
            with self.assertRaises(Unsupported):
                check_version(version, c_driver=False)

    def test_rewrap_identifies_the_runtime_on_the_actual_call(self):
        call, = (s for p in self.vault for s in p.steps if vault_prose.VERSION in s.rules)
        self.assertEqual(call.request["api"], "mongoc_client_encryption_rewrap_many_datakey")
        self.assertIs(call.request["observeCryptVersion"], True)
        self.assertEqual(call.expect.fields["cryptVersion"], sources.ORIGINS["libmongocrypt"]["version"])
        self.assertIs(call.expect.fields["success"], True)

    def test_rewrap_cache_and_cold_read(self):
        plan, missing = self.vault[3:5]
        calls = [s for s in plan.steps if s.request["api"] == "mongoc_client_encryption_decrypt"]
        self.assertEqual([s.request.get("clientSlot", 0) for s in calls], [0, 1, 1])
        self.assertEqual([s.command for s in calls], [None, None, "find"])
        self.assertEqual(sum(s.request["api"] == "mongoc_client_encryption_new" for s in plan.steps), 3)
        for s in calls:
            self.assertEqual(s.request["value"], vault_prose.PAYLOAD)
            self.assertEqual(s.expect.fields["value"], "test")
        invalid, = (s for s in missing.steps if vault_prose.PROVIDER in s.rules)
        self.assertNotIn("provider", invalid.request)
        self.assertEqual(invalid.request["masterKey"], {})
        with self.assertRaises(Violation):
            check(invalid.expect, dict(invalid.expect.fields, error=1, missingProvider=False), {})

    def test_encryption_by_name_matches_id(self):
        plan = vault_prose.application(vault_prose.fixture(sources.rows("vault_prose")))
        by_id, by_name = [s for s in plan.steps if s.request["api"] == "mongoc_client_encryption_encrypt"]
        self.assertEqual(by_name.expect.fields["value"], vault_prose.PAYLOAD)
        self.assertEqual(by_id.expect.fields["value"].name, vault_prose.PAYLOAD.name)
        self.assertEqual(by_id.request["value"], "hello local")
        write, read = plan.steps[-2:]
        self.assertEqual(write.request["document"]["value"], vault_prose.PAYLOAD)
        self.assertEqual(read.expect.fields["rows"], [{"_id": "local", "value": "hello local"}])
