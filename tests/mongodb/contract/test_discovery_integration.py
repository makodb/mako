"""Every changed legacy SDAM schedule keeps an independent input and witness."""

from copy import deepcopy
from dataclasses import replace
import unittest

import discovery_integration as integration
import pool_observations
import sources
from mongo80 import monitor_recovery as model, pool_faults, pool_recovery
from mongo80.terms import Long, Unsupported, Violation, check


class IntegrationEdition(unittest.TestCase):
    def test_all_titles_link_to_unified_cases(self):
        rows = sources.rows("discovery_integration")
        unified = {(r["suite"], r["testIndex"]): r for r in sources.rows("unified")}
        self.assertEqual(len({(r["source"], r["testIndex"]) for r in rows}), 14)
        self.assertEqual(len({r["source"] for r in rows}), 10)
        self.assertEqual(sum(r["commandEvents"] for r in rows), 19)
        self.assertEqual(sum(r["operations"] for r in rows), 91)
        for r in rows:
            self.assertEqual(r["unifiedHistory"], unified[r["unified"], r["testIndex"]]["history"])
        self.assertEqual({r["history"] for r in rows if "history" in r},
                         {model.integration(*key).name for key in model.SHORT})
        self.assertEqual([r["poolHistory"] for r in rows if "poolHistory" in r],
                         [pool_recovery.integration_timeout().name])

    def test_two_hits_change_neither_placement_nor_application_payloads(self):
        for key in model.SHORT:
            short = model.integration(*key)
            regular = (model.history if key[1] == 0 else model.later)(*key)
            self.assertNotEqual(short.name, regular.name)
            self.assertEqual((short.times, regular.times), (2, 4))
            for attr in ("action", "application", "connect_ms", "heartbeat_ms", "after_insert"):
                self.assertEqual(getattr(short, attr), getattr(regular, attr))
            view = short.steps[-3]
            self.assertEqual(len(view.expect.fields["greetingFaults"]), 2)
            self.assertEqual(view.rules, (model.DIAGNOSTICS if key[0] == model.TIMEOUT else model.INTEGRATION,))
            for left, right in zip(short.steps, regular.steps, strict=True):
                self.assertEqual(left.command, right.command)
                if left.command == "insert":
                    self.assertEqual(left.request["documents"], right.request["documents"])
            if key[0] == model.TIMEOUT:
                self.assertEqual(view.review.rule, model.EXACT)
                self.assertEqual(view.review.expect.fields["heartbeatErrors"].fields["unknownCount"], 1)

    def test_error_equality_and_published_count_are_separate(self):
        plan = model.integration(model.TIMEOUT, 1)
        self.assertTrue(plan.steps[3].request["compareMonitorErrors"])
        view = plan.steps[-3]
        pattern = view.expect.fields["heartbeatErrors"]
        same = {"failures": 2, "compared": 2, "different": False,
                "fromStandalone": 1, "fromUnknown": 0, "unknownCount": 1}
        changed = {**same, "different": True, "unknownCount": 2, "fromUnknown": 1}
        check(pattern, same, {})
        check(pattern, changed, {})
        check(view.review.expect, {"heartbeatErrors": same}, {})
        with self.assertRaises(Violation):
            check(view.review.expect, {"heartbeatErrors": changed}, {})
        for value in (dict(same, different=True), dict(changed, different=False), dict(changed, unknownCount=1),
                      dict(changed, fromStandalone=2), dict(changed, failures=1), dict(same, compared=1)):
            with self.assertRaises(Violation):
                check(pattern, value, {})
        with self.assertRaises(Unsupported):
            model.integration(model.COMMAND, 1)

    def test_legacy_events_and_errors(self):
        op = {"object": "testRunner", "name": "waitForEvent",
              "arguments": {"event": "ServerMarkedUnknownEvent", "count": 1}}
        self.assertEqual(integration.translated(op, {}), integration.count_event(integration.UNKNOWN, 1, wait=True))
        item = {"object": "collection", "name": "insertOne", "arguments": {"document": {"_id": 1}}}
        self.assertEqual(integration.translated(dict(item, error=True), {}), dict(item, expectError={"isError": True}))
        self.assertEqual(integration.translated(dict(item, result={"insertedId": 1}), {}),
                         dict(item, expectResult={"insertedId": 1}))
        with self.assertRaises(Unsupported):
            integration.equal({"_id": 1}, {"_id": True}, "identifier")

    def test_timeout_final_snapshot_and_counter_are_independent(self):
        plan = pool_recovery.integration_timeout()
        self.assertIn(plan, pool_faults.histories())
        step, = plan.steps
        self.assertEqual(step.request["install"]["mode"], {"times": 2})
        expected = {"install": {"ok": 1, "count": Long(5)}, "off": {"ok": 1, "count": Long(7)},
                    "before": True, "after": True, "outcome": [{"_id": n} for n in range(1, 5)],
                    "unknown": True, "waitCount": 1, "finalCount": 1, "finalUnknown": 1}
        counts = pool_observations.observe(plan, expected, {})
        pool_observations.validate(step, plan.name, counts, mismatch=False)
        for key in ("finalCount", "finalUnknown"):
            with self.assertRaises(ValueError):
                pool_observations.validate(step, plan.name, {**counts, key: 2}, mismatch=False)
            with self.assertRaises(Violation):
                check(step.expect, {**expected, key: 2}, {})
        altered = deepcopy(step.request)
        altered["install"]["mode"]["times"] = 4
        with self.assertRaisesRegex(ValueError, "unrecognized"):
            pool_observations.observe(replace(plan, steps=(replace(step, request=altered),)), expected, {})
