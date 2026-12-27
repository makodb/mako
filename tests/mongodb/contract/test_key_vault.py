from copy import deepcopy
from dataclasses import replace
from unittest.mock import patch
import unittest
from urllib.parse import parse_qs, urlparse

import bsoncodec
import contract
import driver
from mongo80 import key_vault as model, replica
from mongo80.terms import Binary, Long, Millis, Violation, check
import obligations
import published_vault as audit
import run
import sources


class KeyVaultTests(unittest.TestCase):
    def test_extended_json_status_is_an_int32_on_the_wire(self):
        row, = sources.rows("vault_keys")
        qe, = sources.rows("qe_inputs")
        examples = [row["keyCache"]["documents"][0], row["namedKMS-explicit"]["documents"][0],
                    qe["documents"][0], qe["examples"]["key"]]
        for example in examples:
            self.assertEqual(example["status"], {"$numberInt": "0"})
            encoded = bsoncodec.encode(model.decoded(example))
            restored = bsoncodec.decode(encoded)
            self.assertIs(type(restored["status"]), int)
            self.assertEqual(restored["status"], 0)
            self.assertEqual(audit.ejson(restored), example)
        for literal in (0, True, "2147483648", "-2147483649", "00"):
            with self.assertRaises(ValueError):
                model.decoded({"$numberInt": literal})

    def test_public_source_projections_are_complete_and_guarded(self):
        rows = [(r, e) for r, e in zip(sources.rows("unified"), sources.rows("assertions"), strict=True)
                if r["suite"] in audit.FILES]
        self.assertEqual(len(rows), 21)
        self.assertEqual(sum(len(e["sites"]) for _, e in rows), 92)
        programs = model.histories(sources.rows("vault_keys"))
        self.assertCountEqual([r["history"] for r, _ in rows], [p.name for p in programs])
        for row, entry in rows:
            self.assertTrue(all(s["status"] == "modeled" for s in entry["sites"]))
            obligations.check_case(row, entry)
            for change in (dict(testIndex=True), dict(fileRequirements=[{"csfle": 1}]),
                           dict(operations=["find"]), dict(gate="ordinary"), dict(history="wrong")):
                with self.assertRaises(ValueError):
                    audit.linked(dict(row, **change))
            for site in entry["sites"]:
                with self.assertRaises(ValueError):
                    audit.disposition(row, dict(site, path=site["path"] + "/0"))

    def test_private_replica_disallows_foreign_providers_or_modified_inputs(self):
        programs = contract.vault_programs()
        setup = model.bootstrap()
        plans = run.selected(model.SUITE, None)
        self.assertEqual(list(run.deployments(plans)), [(p.profile, [model.bootstrap(p.profile), p]) for p in programs])
        plan = programs[0]
        self.assertEqual(run.selected(model.SUITE, plan.name), [setup, plan])
        parsed = urlparse(driver.connection_string(32221, plan, None))
        self.assertEqual(parsed.netloc, "127.0.0.1:32221")
        opts = parse_qs(parsed.query)
        self.assertEqual(opts["replicaSet"], [replica.SET_NAME])
        self.assertEqual(opts["retryWrites"], ["false"])
        self.assertEqual(opts["retryReads"], ["false"])
        for port, trust in ((1, "path"), ((1, 2), None), (False, None), (65536, None)):
            with self.assertRaises(ValueError):
                driver.connection_string(port, plan, trust)
        changed = deepcopy(plan)
        s, = (s for s in changed.steps if "providers" in s.request)
        s.request["providers"]["aws"] = {}
        for altered in (changed, replace(plan, steps=plan.steps[:-1]), replace(plan, name="foreign")):
            with self.assertRaises(ValueError):
                list(run.deployments([setup, altered]))
            with self.assertRaises(ValueError):
                driver.connection_string(1, altered, None)
        with self.assertRaises(ValueError):
            driver.connection_string(1, replace(plan, profile="replica"), None)

    def test_alias_postimage_and_preimage_are_distinct(self):
        p = model.program(sources.rows("vault_keys"), "removeKeyAltName", 3)
        original, second = [s.expect.fields["reply"] for s in p.steps if model.ALIAS in s.rules]
        final = p.steps[-2].expect.fields["reply"].fields["cursor"].fields["firstBatch"][0]
        self.assertEqual(original[model.NAMES], [model.OTHER, model.PRIMARY])
        self.assertEqual(second[model.NAMES], [model.PRIMARY])
        self.assertEqual(final, {k: v for k, v in original.items() if k != model.NAMES})
        for unexpected in ([], None, [model.PRIMARY]):
            with self.assertRaises(Violation):
                check(final, {**final, model.NAMES: unexpected}, {})

    def test_generated_key_identity_time_and_value_flow(self):
        p = model.program(sources.rows("vault_keys"), "getKeys", 2)
        first, second = [s.expect for s in p.steps if model.NEW in s.rules and s.command == "insert"]
        rows = p.steps[-2].expect.fields["rows"]
        bindings = {}
        docs = []
        for i, expected in enumerate((first, second)):
            uid = Binary(bytes([i]) * 16, 4)
            material = Binary(bytes([i]) * 123)
            now = Millis(100 + i)
            doc = {"_id": uid, "keyMaterial": material, "status": 0, "creationDate": now, "updateDate": now,
                   "masterKey": {"provider": "local"}}
            cmd = {"insert": model.COLL, "documents": [doc], **model.WC}
            event = {"database": model.DB, "name": "insert", "command": cmd}
            obs = {"events": [event], "success": True, "id": uid}
            for bad in (dict(obs, id=Binary(bytes([3]) * 16, 4)), dict(obs, events=[])):
                with self.assertRaises(Violation):
                    check(expected, bad, bindings.copy())
            check(expected, obs, bindings)
            docs.append(doc)
        check(rows, docs[::-1], bindings)
        for bad in (docs[:1], [docs[1], docs[1]], [docs[0], dict(docs[1], status=Long(0))]):
            with self.assertRaises(Violation):
                check(rows, bad, bindings)

    def test_key_vault_diagnostics_omit_payloads(self):
        failures = []
        program = contract.vault_programs()[0]
        with patch("builtins.print") as out:
            run.record_failure("mongodb", failures, program, 1, program.steps[0], Violation("private-value"))
        self.assertNotIn("private-value", str(out.call_args))
        self.assertNotIn("private-value", str(failures))
        self.assertIn("withheld", failures[0]["reason"])
