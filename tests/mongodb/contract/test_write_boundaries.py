from dataclasses import replace
import unittest

import contract
import ledger
import option_evidence
import reference_findings
import run
from mongo80 import stable_client, write_boundaries as cases
from mongo80.terms import Binary, Violation, check, same_pattern


class WriteBoundaryTests(unittest.TestCase):
    def test_controlled_type_and_value_pairs_are_distinct(self):
        plans = list(cases.histories(driver=False))
        _, manual = ledger.options(plans)
        index = option_evidence.planned({k: manual[k] for k in ("delete", "bulkWrite")}, plans)
        options = {row["path"]: row for row in index["options"]}
        self.assertEqual(options[cases.LIMIT]["typePair"]["planned"], 4)
        self.assertEqual(options[cases.LIMIT]["valuePair"]["planned"], 8)
        self.assertEqual(options[cases.SCHEMA]["typePair"]["planned"], 1)
        self.assertEqual(options[cases.SCHEMA]["typePair"]["example"]["profile"], "replica")

    def test_parser_limits_use_body_and_sequences_with_no_effect_before_control(self):
        for tag, bound in (("negative", -1), ("above", 2), ("fraction", 0.5)):
            for multiple in (False, True):
                for seq in (False, True):
                    plan = cases.deletion(tag, multiple, driver=False, sequence=seq)
                    _, first, read, second, final = plan.steps
                    self.assertEqual(first.request["deletes"][0]["limit"], bound)
                    self.assertEqual(first.invalid_type, cases.LIMIT if tag == "fraction" else None)
                    self.assertEqual(second.request["deletes"][0]["limit"], 0 if multiple else 1)
                    for step in (first, second):
                        self.assertEqual(step.sequence, "deletes" if seq else None)
                        self.assertEqual("wire.sequence" in step.rules, seq)
                    self.assertTrue(option_evidence.only_change(first.request, second.request, cases.LIMIT))
                    check(first.expect, {"ok": 0, "code": 9, "errmsg": "limit"}, {})
                    with self.assertRaises(Violation):
                        check(first.expect, {"ok": 0, "code": 14, "errmsg": "limit"}, {})
                    check(second.expect, {"ok": 1, "n": 2 if multiple else 1}, {})
                    rows = read.expect.fields["cursor"].fields["firstBatch"]
                    self.assertEqual([r["_id"] for r in rows], [1, 4])
                    self.assertEqual(final.expect.fields["cursor"].fields["firstBatch"], [] if multiple else rows[1:])

    def test_driver_requires_rejection_even_for_integer_inputs(self):
        for plan in cases.histories(driver=True):
            if "_delete_" in plan.name:
                bad = plan.steps[1].expect.fields
                self.assertIs(bad["success"], False)
                self.assertEqual(bad["error"].fields["code"], 9)
                self.assertTrue(plan.steps[3].expect.fields["success"])

    def test_only_the_supported_topology_supplies_the_positive_control(self):
        for driver in (False, True):
            typed = cases.writes.history("bulkWrite", cases.SCHEMA, driver=driver)
            unsupported = cases.standalone(driver=driver)
            self.assertEqual((typed.profile, unsupported.profile), ("replica", "standalone"))
            self.assertTrue(same_pattern(typed.steps[3].request, unsupported.steps[1].request))
            self.assertEqual(unsupported.steps[1].invalid_type, None)
            self.assertTrue(same_pattern(typed.steps[2], unsupported.steps[2]))
            if driver:
                self.assertEqual(cases.monitored(typed).profile, "replica")
                self.assertFalse(cases.monitored(unsupported).steps[1].expect.fields["success"])

    def test_direct_replica_event_adds_a_preference_without_changing_the_call(self):
        for plan in stable_client.ordinary(cases.histories(driver=True)):
            for step in plan.steps:
                self.assertNotIn("$readPreference", step.request["command"])
                event = step.expect.fields["events"][0]["command"]
                if plan.profile == "replica":
                    self.assertEqual(event.fields["$readPreference"], {"mode": "primaryPreferred"})
                    self.assertNotIn("$readPreference", event.absent)
                    self.assertIn("client.option_direct", step.rules)
                else:
                    self.assertNotIn("$readPreference", event.fields)
                    self.assertIn("$readPreference", event.absent)
                    self.assertNotIn("client.option_direct", step.rules)

    def test_two_state_collections_and_one_declared_field(self):
        plan = cases.declared(driver=False)
        first, middle, valid, final, esc, ecoc = plan.steps[-6:]
        ns = first.request["nsInfo"][0]
        self.assertIsInstance(ns["encryptionInformation"], Binary)
        self.assertTrue(option_evidence.only_change(first.request, valid.request, cases.SCHEMA))
        config = valid.request["nsInfo"][0]["encryptionInformation"]["schema"][ns["ns"]]
        self.assertEqual(config, plan.steps[0].request["encryptedFields"])
        self.assertEqual([row["path"] for row in config["fields"]], ["private"])
        for step, field in ((esc, "escCollection"), (ecoc, "ecocCollection")):
            self.assertEqual(step.request["find"], config[field])
            self.assertEqual(step.expect.fields["cursor"].fields["firstBatch"], [])
        for step, size in ((middle, 2), (final, 3)):
            self.assertEqual(len(step.expect.fields["cursor"].fields["firstBatch"]), size)
        client = next(p for p in stable_client.ordinary(cases.histories(driver=True)) if p.name.endswith("_declared"))
        for p in (plan, client):
            self.assertEqual(p.profile, "replica")
            self.assertFalse(run.independent_tail(p, len(p.steps) - 6))
            self.assertTrue(run.independent_tail(p, len(p.steps) - 5))
            self.assertFalse(run.independent_tail(replace(p, profile="standalone"), len(p.steps) - 5))

    def test_suite_and_comparison_registry(self):
        self.assertEqual(len(contract.OPTION_TYPES), len({m.SUITE for m in contract.OPTION_TYPES.values()}))
        for prefix, module in contract.OPTION_TYPES.items():
            self.assertTrue(all(p.name.startswith(prefix) for p in module.histories(driver=False)))
        context = {"option.limit_binary": {}, "option.bulk_schema": {}, "option.bulk_unsupported": {}}
        name = "write_type_delete_deletes_limit"
        for history, key in ((name, "option.write_state"), ("driver-" + name, "client.option_pair")):
            known = {key: {}, **context}
            self.assertEqual(reference_findings.classify(history, [key], known)[1], ["option.limit_binary"])
            self.assertEqual(reference_findings.classify(history, [key], {key: {}})[0], "Needs classification")
            self.assertEqual(reference_findings.classify(history + "_other", [key], known)[0], "Needs classification")
