from dataclasses import replace
import unittest

import contract
import driver
import run
from mongo80 import server_faults
from mongo80 import stream_recovery as recovery
from mongo80.terms import Long, Violation, check


class WatchFailures(unittest.TestCase):
    def test_focused_and_single_case_selections_prepare_the_private_replica(self):
        plans = list(recovery.histories())
        for case, expected in ((None, plans), (plans[-1].name, plans[-1:])):
            selected = run.selected("stream-recovery", case)
            self.assertEqual(selected, [server_faults.bootstrap(), *expected])
            self.assertEqual(list(run.deployments(selected)), [(server_faults.PROFILE, selected)])

    def test_bounded_failure_and_paired_callbacks(self):
        for plan, names, outcomes in zip(recovery.histories(),
                                        (["aggregate"], ["getMore", "aggregate"], ["getMore", "killCursors"]),
                                        ("F", "FSF", "FFSS"), strict=True):
            self.assertFalse(plan.retry_reads)
            control, = [i for i, s in enumerate(plan.steps) if "mode" in s.request.get("command", {})
                        and s.request["command"]["mode"] != "off"]
            point, action, off = plan.steps[control:control+3]
            self.assertEqual(point.request["command"]["data"]["failCommands"], names)
            self.assertEqual(point.request["command"]["mode"], {"times": outcomes.count("F")})
            self.assertEqual(off.request["command"]["mode"], "off")
            fields = action.expect.fields
            paired = fields["attemptEvents"]
            self.assertEqual([row["commandName"] for row in paired[::2]], [e["name"] for e in fields["events"]])
            self.assertEqual([row["phase"] for row in paired[1::2]],
                             ["failed" if s == "F" else "succeeded" for s in outcomes])
            for first, last in zip(paired[::2], paired[1::2], strict=True):
                self.assertEqual(first["requestId"].name, last["requestId"].name)
                if last["phase"] == "failed":
                    with self.assertRaises(Violation):
                        check(last, {"requestId": Long(41), "phase": "failed", "commandName": first["commandName"],
                                     "failure": {"ok": 0, "code": 43, "errmsg": "lost"}},
                              {first["requestId"].name: Long(40)})

    def test_no_substitute_controls_or_extra_retries(self):
        for plan in recovery.histories():
            self.assertIn("retryReads=false", driver.connection_string(23061, plan, None))
            for altered in (replace(plan, retry_reads=True), replace(plan, steps=plan.steps[:-1])):
                with self.assertRaisesRegex(ValueError, "unreviewed server fault"):
                    driver.connection_string(23061, altered, None)
            self.assertIn(plan, contract.compile_plans("stream-recovery"))
