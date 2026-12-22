from copy import deepcopy
from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
import driver
from mongo80 import apm, discovery_callbacks as model
from mongo80.terms import Long, ObjectId, Violation, check


OID = ObjectId(bytes(range(12)))
OTHER = ObjectId(b"X" * 12)


def sample(phase, **values):
    return {f"mongoc_apm_{phase}_get_{field}": value for field, value in dict(context=True, **values).items()}


def change(before, after):
    return sample("topology_changed", topology_id=OID, previous_description=before, new_description=after)


def opened(failed):
    beat = dict(duration=Long(14), host=True, awaited=False)
    if failed:
        error = dict(clientDomain=True, connectCode=True, message="hello failed")
        result = sample("server_heartbeat_failed", **beat, error=error)
    else:
        result = sample("server_heartbeat_succeeded", **beat, reply={"ok": 1.0, "maxWireVersion": 25})
    return [sample("topology_opening", topology_id=OID), change("Unknown", "Single"),
            sample("server_opening", topology_id=OID, host=True),
            sample("server_heartbeat_started", host=True, awaited=False), result,
            sample("server_changed", host=True, topology_id=OID, previous_description="Unknown",
                   new_description="Unknown" if failed else "Standalone"), change("Single", "Single")]


class DiscoveryCallbacks(unittest.TestCase):
    def test_table_is_copied_before_selection_and_freed_once(self):
        histories = model.histories()
        self.assertEqual(list(contract.compile_plans(model.SUITE)), histories)
        self.assertEqual(len(histories), 4)
        for plan in histories:
            apis = [call.request["api"] for call in plan.steps]
            self.assertEqual(apis[1:13], [apm.NEW, *model.HOOKS, apm.INSTALL, apm.FREE])
            self.assertEqual(apis[13], "mongoc_client_select_server")
            self.assertEqual(apis[-1], "mongoc_client_destroy")
            self.assertTrue(all(not s.expect.fields["discovery"] for s in plan.steps[11:13] + plan.steps[14:-1]))
            self.assertTrue(all(not s.expect.fields["callbacks"] for s in plan.steps[11:]))
            self.assertEqual(sum("closeHello" in s.request for s in plan.steps), int(len(apis) == 15))
            self.assertTrue(all(s.command is None for s in plan.steps))

    def test_callback_order_context_address_and_id_through_close(self):
        for failed in (True, False):
            plan = model.history(True, failed)
            select = plan.steps[13].expect.fields["discovery"]
            close = plan.steps[-1].expect.fields["discovery"]
            replies = opened(failed)
            shutdown = [sample("server_closed", host=True, topology_id=OID), change("Single", "Unknown"),
                        sample("topology_closed", topology_id=OID)]
            env = {}
            check(select, replies, env)
            check(close, shutdown, env)
            for expected, events in ((select, replies), (close, shutdown)):
                for bad in (events[:-1], events[::-1], events + events[:1]):
                    with self.assertRaises(Violation):
                        check(expected, bad, env.copy() if expected is close else {})
                for i, row in enumerate(events):
                    for k in row:
                        bad = deepcopy(events)
                        if k.endswith("_topology_id"):
                            bad[i][k] = OTHER
                        elif k.endswith("_error"):
                            bad[i][k]["clientDomain"] = False
                        elif k.endswith("_duration"):
                            bad[i][k] = Long(-1)
                        elif k.endswith("_reply"):
                            bad[i][k]["maxWireVersion"] = 24
                        elif type(row[k]) is bool:
                            bad[i][k] = not row[k]
                        else:
                            bad[i][k] = "Other"
                        with self.subTest(key=k), self.assertRaises(Violation):
                            check(expected, bad, env.copy() if expected is close else {})
            with self.assertRaises(Violation):
                check(select, opened(not failed), {})

    def test_interruption_must_be_observed_and_selection_must_fail(self):
        call = model.history(False, True).steps[13]
        fields = dict(success=False, closedHello=True, selectionError=True, events=[], callbacks=[], discovery=opened(True))
        check(call.expect, fields, {})
        for bad in (dict(success=True), dict(selectionError=False), dict(closedHello=False), dict(value=1)):
            with self.assertRaises(Violation):
                check(call.expect, {**fields, **bad}, {})
        for key, wrong in (("connectCode", False), ("message", "")):
            bad = deepcopy(fields)
            bad["discovery"][4]["mongoc_apm_server_heartbeat_failed_get_error"][key] = wrong
            with self.assertRaises(Violation):
                check(call.expect, bad, {})

    def test_require_exact_reviewed_interruption_before_running(self):
        plan = model.history(False, True)
        bad = [replace(plan, profile="replica"), replace(plan, steps=plan.steps[:-1])]
        for key, value in (("closeHello", 1), ("write", 0), ("closeHello", False)):
            changed = deepcopy(plan)
            changed.steps[13].request[key] = value
            bad.append(changed)
        with patch("driver.invoke") as run, patch("driver.loss.discard_first") as relay:
            for altered in bad:
                with self.assertRaisesRegex(ValueError, "invalid discovery callback"):
                    contract.validate([altered], contract.rulebook(), "client")
                with self.assertRaisesRegex(ValueError, "invalid discovery callback"):
                    driver.observe(None, 12345, altered)
            for port in (0, True, (123, 345), 65536):
                with self.assertRaisesRegex(ValueError, "one private port"):
                    driver.observe(None, port, plan)
            relay.assert_not_called()
            run.assert_not_called()
