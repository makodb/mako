import unittest
from dataclasses import replace

from mongo80 import decrypt_events as event, key_vault as v, qe_prose_creation as creation
from mongo80 import replica, vault_prose
from mongo80.terms import Binary, Kind, Ref, Unsupported, Violation, check
import run
import sources
import vault_cases


class EncryptionProseTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.inputs = sources.rows("qe_inputs")
        cls.examples = sources.rows("vault_prose")

    def test_inventory_links(self):
        sections = sources.rows("encryption_prose")
        linked = vault_cases.links(self.examples, self.inputs)
        self.assertEqual([r["case"] for r in sections], list(range(1, 29)))
        for row in sections:
            self.assertEqual(row["histories"], [p.name for p in linked.get(row["case"], [])])
            self.assertTrue(row["histories"] or row["limitation"])
        self.assertEqual(len(linked), 9)
        self.assertIn("8.2", sections[26]["limitation"])

    def test_command_and_network_failures(self):
        command, network, invalid, success = event.histories(self.examples)
        for p in command, network:
            enable, call, disable = p.steps[-3:]
            self.assertEqual(enable.request["command"]["data"].get("closeConnection", False), p is network)
            self.assertEqual(disable.request["command"]["mode"], "off")
            completion, = call.expect.fields["aggregateCompletions"]
            self.assertEqual(completion.fields["phase"], "failed")
            self.assertFalse(call.expect.fields["success"])
        for p in invalid, success:
            insert, call = p.steps[-2:]
            self.assertEqual(insert.request.get("invalidLocalFixture", False), p is invalid)
            completion, = call.expect.fields["aggregateCompletions"]
            self.assertEqual(completion["phase"], "succeeded")
            self.assertEqual(call.expect.fields["success"], p is success)
            value = completion["reply"].fields["cursor"].fields["firstBatch"][0].fields["encrypted"]
            self.assertEqual(value, event.INVALID if p is invalid else vault_prose.PAYLOAD)

    def test_fixture_is_private_and_immutable(self):
        p = event.histories(self.examples)[2]
        example = Binary(b"example", 6)
        req = dict(p.steps[-2].request, document={"encrypted": example})
        invalid = event.invalid_fixture(req)["document"]["encrypted"]
        self.assertNotEqual(example, invalid)
        self.assertEqual(req["document"]["encrypted"], example)
        self.assertTrue(Kind.ENCRYPTED.accepts(invalid))
        with self.assertRaises(Unsupported):
            event.invalid_fixture(dict(req, database="other"))
        with self.assertRaises(ValueError):
            list(run.deployments([v.bootstrap(p.profile), replace(p, steps=p.steps[:-1])]))
        self.assertEqual(p.profile, replica.VAULT_FAULTS)

    def test_generated_uuid_and_missing_options(self):
        for i, p in enumerate(creation.histories(self.inputs), 1):
            cmd, = [s for s in p.steps if s.request["api"] == v.PREFIX + "create_encrypted_collection"]
            self.assertEqual(cmd.request["collection"], creation.COLLECTION)
            options = cmd.request["opts"]
            if i == 2:
                self.assertEqual(options, {})
                self.assertTrue(any(s.command == "listCollections" and s.expect.fields["rows"] == [] for s in p.steps))
                continue
            field, = options["encryptedFields"]["fields"]
            self.assertIs(field["keyId"], False if i == 3 else None)
            if i == 3:
                self.assertEqual(cmd.expect.fields["error"], 14)
                continue
            uid = cmd.expect.fields["output"]["encryptedFields"]["fields"][0]["keyId"]
            self.assertIsInstance(uid, Ref)
            if i == 4:
                opt, = [s for s in p.steps if s.request["api"].endswith("set_keyid")]
                self.assertEqual(uid, opt.request["id"])
            insert, = [s for s in p.steps if s.request["api"] == "mongoc_collection_insert_one"]
            self.assertEqual(insert.expect.fields["success"], i == 4)

    def test_random_payload_size_relationships(self):
        program = vault_prose.histories(self.examples)[-1]
        sizes = [s.expect.fields["payloadSize"] for s in program.steps if "observePayloadSize" in s.request]
        self.assertEqual(len(sizes), 3)
        env = {}
        check(sizes[0], 100, env)
        check(sizes[1], 100, env)
        check(sizes[2], 101, env)
        for pattern, bad in ((sizes[1], 99), (sizes[1], 101), (sizes[2], 100), (sizes[2], 99)):
            with self.assertRaises(Violation):
                check(pattern, bad, env)
