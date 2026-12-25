"""No arbitrary operation ID can be introduced into the private C schedule."""

from dataclasses import replace
import unittest
from unittest.mock import Mock, patch

import contract
import driver
from mongo80 import interrupt, monitored_interrupt as cases
from mongo80.terms import Long, Violation, check, resolve
import run


class MonitoredInterrupt(unittest.TestCase):
    def setUp(self):
        self.plan = cases.history()
        self.wait, self.reject, self.live, self.cancel, self.write = self.plan.steps[2:7]
        self.row = {"opid": 31, "op": "insert", "ns": interrupt.NS, "active": True,
                    "command": {"insert": "reports", "comment": interrupt.TAG}}

    def result(self, step, reply, **fields):
        cmd = step.request
        event = {"name": step.command, "database": cmd["database"], "command": cmd["command"]}
        return {"events": [event], "success": True, "reply": reply, **fields}

    def test_no_literals_external_addresses_or_altered_order(self):
        self.assertEqual(self.plan.steps[6 - self.write.start_before], self.wait)
        self.assertEqual([group for _, group in run.deployments([interrupt.interrupted(), self.plan])],
                         [[interrupt.interrupted()], [self.plan]])
        for step, modified in (
                (self.wait, replace(self.wait, window=90)), (self.write, replace(self.write, start_before=2)),
                (self.live, replace(self.live, request=self.wait.request)),
                (self.reject, replace(self.reject, request=self.cancel.request)),
                (self.cancel, replace(self.cancel, request={**self.cancel.request,
                                                          "command": {"killOp": 1, "op": 31}}))):
            plan = replace(self.plan, steps=tuple(modified if s is step else s for s in self.plan.steps))
            with self.assertRaisesRegex(ValueError, "private interruption"):
                contract.validate([plan], contract.rulebook(), "client")
            with self.assertRaisesRegex(ValueError, "private C interruption"):
                with driver.live_interruption(None, 29300, plan):
                    self.fail("unregistered C calls")

    def test_empty_lock_observation_then_unique_operation_then_same_id(self):
        env = {}
        empty = self.result(self.wait, {"ok": 1, "fsyncLock": True, "inprog": []})
        ready = self.result(self.wait, {"ok": 1, "fsyncLock": True, "inprog": [self.row]})
        issue = Mock(side_effect=[empty, ready])
        with patch("driver.time.sleep") as delay:
            check(self.wait.expect, driver.refresh_cache(self.wait, issue), env)
            delay.assert_called_once()
        self.assertEqual(issue.call_count, 2)
        for s in (self.reject, self.cancel):
            self.assertEqual(resolve(s.request["command"], env)["op"], 31)
        for n in (32, "31", True):
            cursor = {"id": Long(0), "firstBatch": [{**self.row, "opid": n}]}
            with self.assertRaises(Violation):
                check(self.live.expect, self.result(self.live, {"ok": 1, "cursor": cursor}), env)
        for rows in ([self.row, self.row], [{**self.row, "active": False}], [{**self.row, "ns": "other"}]):
            bad = self.result(self.wait, {"ok": 1, "fsyncLock": True, "inprog": rows})
            with self.assertRaises(Violation):
                check(self.wait.expect, driver.refresh_cache(self.wait, Mock(side_effect=[bad])), {})

    def test_command_failure_and_single_write_error_are_disjoint(self):
        cmd = {"ok": 0, "code": 11601, "errmsg": "interrupted"}
        error = {"domain": "server", "code": 11601, "message": "interrupted"}
        item = {"ok": 1, "n": 0, "writeErrors": [{"index": 0, "code": 11601, "errmsg": "interrupted"}]}

        def verify(reply, **options):
            result = self.result(self.write, reply, **options)
            value, = driver.project_observations(self.plan, [self.write], [result])
            check(self.write.expect, value, {})

        verify(cmd, success=False, error=error)
        verify(item)
        for reply, options in ((cmd, {}), (cmd, {"success": False, "error": {**error, "code": 50}}),
                               (item, {"success": False, "error": error}), ({**item, "n": 1}, {}),
                               (item, {"events": []}), ({"ok": 1, "n": 1}, {})):
            with self.assertRaises(Violation):
                verify(reply, **options)
