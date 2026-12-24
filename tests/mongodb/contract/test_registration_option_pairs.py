"""Only the owned registration batch may receive the private address."""

from dataclasses import replace
from types import SimpleNamespace
import unittest

import driver
import ledger
import option_evidence
import run
from mongo80 import owners, registration_option_pairs as cases, replica, stable_client
from mongo80.terms import Long, Timestamp, Violation, check


class RegistrationTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = list(cases.histories(driver=False))
        cls.client = list(stable_client.ordinary(cases.histories(driver=True)))
        cls.cluster = SimpleNamespace(profile=replica.SHARDS, port=22070, data_port=22071)

    def test_five_options_and_four_independent_value_changes(self):
        _, manual = ledger.options(self.raw)
        e = option_evidence.planned({c: manual[c] for c in cases.SCOPE}, self.raw)
        self.assertEqual(e["totals"]["typePair"]["planned"], 5)
        self.assertEqual({r["path"] for r in e["options"] if "valuePair" in r},
                         {"name", "primaryShard", "key", "bounds"})
        for plan in self.raw + self.client:
            for i, step in enumerate(plan.steps, 1):
                if step.command in cases.SCOPE:
                    f = step.expect.fields
                    rejected = f.get("success") is False or f.get("ok") == cases.Number(0)
                    self.assertEqual(run.independent_tail(plan, i), rejected)
                    self.assertFalse(run.independent_tail(replace(plan, steps=plan.steps[:-1]), i))

    def test_registration_materializes_the_address_only_in_the_command_argument(self):
        p = self.client[0]
        prepared = run.registration_inputs(p, self.cluster)
        address = run.member_bindings(self.cluster)[owners.ADDRESS.name]
        self.assertEqual(address, "dataRS/localhost:22071")
        for original, step in zip(p.steps, prepared.steps, strict=True):
            if step.command == "addShard":
                self.assertEqual(original.request["command"]["addShard"], owners.ADDRESS)
                self.assertEqual(step.request["command"]["addShard"], address)
                self.assertEqual(original.expect, step.expect)
                sent, = step.expect.fields["events"]
                self.assertEqual(sent["command"].fields["addShard"], owners.ADDRESS)
            else:
                self.assertEqual(original, step)
        for plan in (prepared, *self.client[1:]):
            self.assertEqual(len(list(driver.inputs(plan))), len(plan.steps))
        invalid = [SimpleNamespace(profile=replica.SHARDS, port=22070, data_port=n)
                   for n in (False, 0, 65536, "22071")]
        invalid.append(SimpleNamespace(profile=replica.ROUTER))
        for deployment in invalid:
            with self.assertRaises(ValueError):
                run.registration_inputs(p, deployment)
        for altered in (self.client[1], replace(p, steps=p.steps[:-1]), prepared):
            with self.assertRaises(ValueError):
                run.registration_inputs(altered, self.cluster)

    def test_malformed_bounds_preserve_the_separate_error_check_on_both_paths(self):
        raw, = [s for s in self.raw[-1].steps if s.invalid_type == "bounds"]
        client, = [s for s in self.client[-1].steps if "client.merge_type" in s.rules]
        reply = {"ok": 0, "errmsg": "invalid bounds"}
        check(raw.expect, reply, {})
        with self.assertRaises(Violation):
            check(raw.review.expect, reply, {})
        with self.assertRaises(Violation):
            check(client.review.expect, {"reply": reply}, {})
        issue = client.expect.fields["error"]
        check(issue, {"domain": "server", "code": 17, "message": "invalid bounds"}, {"mergeReply": reply})
        with self.assertRaises(Violation):
            check(issue, {"domain": "server", "code": 14, "message": "invalid bounds"}, {"mergeReply": reply})

    def test_registration_time_order_and_stability(self):
        env = run.member_bindings(self.cluster)
        first = cases.roster(initial=True).expect
        later = cases.roster().expect
        config = {"_id": "config", "host": env["configConnection"], "topologyTime": Timestamp(10)}
        east = {"_id": "east", "host": env["dataConnection"], "topologyTime": Timestamp(11)}

        def reply(*rows):
            return {"ok": 1, "cursor": {"ns": "config.shards", "id": Long(0), "firstBatch": list(rows)}}

        for t in (9, 10):
            with self.assertRaises(Violation):
                check(first, reply(config, {**east, "topologyTime": Timestamp(t)}), dict(env))
        check(first, reply(config, east), env)
        check(later, reply(config, east), env)
        for rows in ((east, config), (config,), (config, east, east),
                     (config, {**east, "topologyTime": Timestamp(12)}),
                     (config, {**east, "host": env["configConnection"]})):
            with self.assertRaises(Violation):
                check(later, reply(*rows), env)
