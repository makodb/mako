from copy import deepcopy
import unittest

import contract
import driver_model
import sources
import wire
from mongo80 import silent_hints as model
from mongo80.terms import IfPresent, Unsupported, Violation


def request(event):
    command = deepcopy(event["command"].fields)
    command["$db"] = event["database"]
    if "updates" in command:
        [stmt] = command["updates"]
        command["updates"] = [{k: v for k, v in stmt.fields.items() if type(v) is not IfPresent}]
    return command


class SilentWrites(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = {p.name: p for p in contract.compile_plans("silent-hints")}

    def test_version_scope_and_traceability(self):
        rows = [r for r in sources.rows("unified") if r["suite"].endswith(model.SUFFIX + ".json")]
        self.assertEqual(len(rows), 52)
        self.assertEqual(sum(r["gate"] == "other-version" for r in rows), 26)
        self.assertEqual({r["history"] for r in rows if "checked" in r}, self.plans.keys())
        self.assertEqual(len(self.plans), 26)
        for item in sources.rows("silent_hints"):
            self.assertEqual(set(item), {"suite", "testIndex", "documents", "arguments"})
            with self.assertRaises(Unsupported):
                model.published({**item, "outcome": []})

    def test_unqualified_delete_many_refusal_is_independent_of_published_dispatch(self):
        from mongo80.terms import Long, check
        found = []
        for name, plan in self.plans.items():
            for step in plan.steps:
                if not getattr(step, "review", None):
                    continue
                found.append(name)
                self.assertEqual(step.command, "delete")
                self.assertEqual(step.review.rule, model.REFUSAL)
                self.assertEqual(step.expect.fields["events"][0]["name"], "delete")
                local = {"events": [], "server": Long(0), "reply": {}, "code": 1, "message": "unsupported"}
                check(step.review.expect, local, {})
                with self.assertRaises(Violation):
                    check(step.expect, local, {})
        self.assertCountEqual(found, ["driver-silent_hint_bulkWrite-deleteMany_" + k for k in ("name", "key")])

    def test_each_peer_profile_has_a_deployment_check(self):
        for case in model.CASES:
            peer, script = case.compile()
            self.assertEqual(script, (None,))
            seed, *calls, read = self.plans["driver-" + case.name].steps
            self.assertEqual(seed.command, "insert")
            self.assertEqual(read.expect.fields["rows"], [{"_id": 1, "x": 11}])
            self.assertEqual(read.request["filter"], {"_id": 1})
            self.assertEqual(calls[0].request["collectionWriteConcern"], {"w": 0})
            self.assertFalse(calls[0].expect.fields["acknowledged"])
            live, = [s for s in calls if s.command]
            simulated, = [s for s in peer.steps if s.command]
            self.assertEqual(live.request["api"], simulated.request["api"])
            self.assertEqual(live.expect.fields["reply"], {})
            self.assertEqual(live.command, simulated.command)
            self.assertEqual(live.request["api"], model.api(case.method))
            self.assertTrue(all("client.hint_socket" not in s.rules for s in calls))

    def test_requires_the_exact_hint_header_and_concern(self):
        for case in model.CASES:
            plan, _ = case.compile()
            event, = [e for step in plan.steps for e in step.expect.fields["events"]]
            body = request(event)
            section = {"delete": "deletes", "update": "updates"}.get(event["name"])

            def verify(fields, flags=2):
                driver_model.verify_hint_write(wire.frame(1, fields, section, flags), event, case.hello())

            verify(body)
            for flags in (0, 2 | (1 << 16)):
                with self.assertRaises(Violation):
                    verify(body, flags)
            for change in ({"writeConcern": {"w": 1}}, {"lsid": {}}, {"txnNumber": 2}):
                with self.assertRaises(Violation):
                    verify({**body, **change})
            item = body[section][0] if section else body
            self.assertEqual(item["hint"], {"_id": 1} if case.document else "_id_")
            item["hint"] = "_id_" if case.document else {"_id": 1}
            with self.assertRaises(Violation):
                verify(body)

    def test_entity_scope_does_not_leak_to_control_reads(self):
        for plan in self.plans.values():
            self.assertNotIn("collectionWriteConcern", plan.steps[-1].request)
            self.assertNotIn("collectionWriteConcern", plan.steps[0].request)
            self.assertEqual(sum("collectionWriteConcern" in s.request for s in plan.steps), 1)
