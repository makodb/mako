from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
import contract_export
import driver_model
import sources
from mongo80 import command_logs as log, selection_logs as selection, selection_outage as outage
from mongo80.terms import Long, Unsupported, Violation, check


class SelectionOutage(unittest.TestCase):
    def test_failed_greetings_have_independent_peer_and_control_histories(self):
        compiled = set()
        for case in outage.CASES:
            plan, script = case.compile()
            compiled.add(plan.name)
            self.assertFalse(script)
            with self.assertRaisesRegex(ValueError, "callback lifetime"):
                contract.validate([plan], contract.rulebook(), "client")
            peer = contract_export.publish(plan, contract.rulebook(), case, script)["driverPeer"]
            self.assertIsNone(peer["limits"])
            self.assertEqual(peer["handshake"], contract_export.term(case.greeting()))
            self.assertEqual(plan.profile, selection.PROFILES[case.suite])
            self.assertTrue(all(not s.expect.fields["events"] for s in plan.steps))
            with self.assertRaises(Unsupported):
                replace(case, index=0).compile()
        self.assertEqual(len(compiled), 4)
        self.assertTrue(compiled.isdisjoint(p.name for p in contract.compile_plans("all")))
        rows = [(r, a) for r, a in zip(sources.rows("unified"), sources.rows("assertions"), strict=True)
                if r.get("history") in compiled]
        self.assertEqual(len(rows), 4)
        for row, assertions in rows:
            self.assertTrue(all(s["status"] == "modeled" for s in assertions["sites"]))
            control, = [s for s in assertions["sites"] if s["subject"] == "failPoint"]
            self.assertEqual(control["serverHistory"], "native-" + row["history"])
            self.assertEqual(control["basis"], "serverInstallation")

    def test_unknown_state_and_operation_id_across_all_messages(self):
        for case in outage.CASES:
            plan, _ = case.compile()
            ready = plan.steps[4].expect.fields["descriptions"]
            check(ready, [{"type": "Unknown"}], {})
            for invalid in ([], [{"type": "Standalone"}]):
                with self.assertRaises(Violation):
                    check(ready, invalid, {})
            call, = (s for s in plan.steps if s.expect.fields["logs"])
            rows = call.expect.fields["logs"]
            op = "bulkWrite" if case.method == "clientBulkWrite" else "insert"
            args = {"operation": op, "operationId": Long(32), "selector": {}, "topologyDescription": "{}"}
            env = {}
            for row, label, extra in zip(rows, (selection.BEGIN, selection.WAIT, selection.FAIL),
                                         ({}, {"remainingTimeMS": Long(8)}, {"failure": {}}), strict=True):
                data = {**args, "message": label, **extra}
                expected = row["calls"][log.DATA]
                check(expected, data, env)
                if label != selection.BEGIN:
                    with self.assertRaises(Violation):
                        check(expected, {**data, "operationId": Long(33)}, env)

    def test_unpublished_program_cannot_start_listener(self):
        case = outage.CASES[0]
        plan, replies = case.compile()
        with patch.object(driver_model.socketserver, "TCPServer") as server:
            for invalid in (replace(plan, application="other"), replace(plan, steps=plan.steps[1:])):
                with self.assertRaises(Violation):
                    driver_model.exercise(None, case, invalid, replies)
            with self.assertRaises(Violation):
                driver_model.exercise(None, case, plan, ({"ok": 1},))
            server.assert_not_called()
