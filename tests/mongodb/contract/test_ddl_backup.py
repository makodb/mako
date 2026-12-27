"""Coverage and failure controls for a locking router flush during one live DDL."""

from dataclasses import replace
import unittest
from unittest.mock import patch

import ledger
import option_evidence
import run
import voter_target
from mongo80 import ddl_backup as model, replica, reshard_recovery as recovery, voters
from mongo80.terms import Unsupported, Violation, check


class BackupRefinementTests(unittest.TestCase):
    def test_isolated_fixture_and_dispatch_order(self):
        plan = model.history()
        self.assertEqual(list(run.deployments([plan])), [(replica.VOTERS, [plan])])
        self.assertTrue(voter_target.recovery_selection([plan]))
        with self.assertRaises(ValueError):
            voter_target.recovery_selection([recovery.history(), plan])
        index, = [i for i, s in enumerate(plan.steps) if s.command == "refineCollectionShardKey"]
        change = plan.steps[index]
        armed, flush, lock = plan.steps[index - change.start_before:index]
        self.assertEqual(armed.before, (model.configure(model.POINT, True),))
        self.assertEqual(flush.before, (model.reached(),))
        self.assertEqual(change.before, (model.configure(model.POINT, False),))
        self.assertEqual(lock.request, {**flush.request, "lock": True})
        for step in (armed, flush, lock, change):
            self.assertEqual(step.via, "router")
        for target in ("memory", "durable"):
            with self.assertRaises(ValueError):
                voter_target.deployment(target, None, None, [plan])
        with self.assertRaises(Unsupported):
            model.configure(recovery.RECIPIENT, True)

    def test_router_pair_is_limited_to_the_paused_change(self):
        plan = model.history()
        _, manual = ledger.options([plan])

        def pairs(p):
            data = option_evidence.planned({"fsync": manual["fsync"]}, [p])
            return data["totals"]["valuePair"]["planned"]

        self.assertEqual(pairs(plan), 1)
        for changed in (replace(model.flush(False), via="primary"), replace(model.flush(False), before=()),
                        replace(model.flush(False), fresh_client=True)):
            forged = replace(plan, steps=tuple(changed if s == model.flush(False) else s for s in plan.steps))
            self.assertEqual(pairs(forged), 0)
            with self.assertRaises(ValueError):
                voter_target.recovery_selection([forged])
        self.assertEqual(pairs(replace(plan, name="unregistered")), 0)

    def test_failure_must_identify_the_conflict(self):
        expected = model.flush(True).expect
        base = {"ok": 0.0, "errmsg": "router " + model.MESSAGE}
        for fields in ({}, {"code": 0}, {"code": 9}):
            check(expected, {**base, **fields}, {})
        for change in ({"ok": 1}, {"errmsg": "busy"}, {"code": "9"}, {"code": True}):
            with self.assertRaises(Violation):
                check(expected, {**base, **change}, {})

    def test_three_member_index_reply(self):
        build, = [s for s in model.history().steps if "backup.ddl_index" in s.rules]
        hosts = ["localhost:21001", "localhost:21002", "localhost:21003"]
        env = {ref.name: address for ref, address in zip(voters.HOSTS, hosts, strict=True)}

        def verify(addresses, count=3, prefix="config/"):
            body = {"ok": 1, "numIndexesBefore": 2, "numIndexesAfter": count}
            check(build.expect, {"ok": 1, "raw": {prefix + ",".join(addresses): body}}, env)

        verify(hosts[::-1])
        for addresses in (hosts[:2], [*hosts, hosts[0]], [hosts[1], hosts[0], "foreign"]):
            with self.assertRaises(Violation):
                verify(addresses)
        with self.assertRaises(Violation):
            verify(hosts, count=2)
        with self.assertRaises(Violation):
            verify(hosts, prefix="/")

    def test_early_failure_releases_original_coordinator(self):
        with patch("voter_target.targets.available_port", side_effect=range(21000, 21006)):
            group = voter_target.RecoveryGroup("mongodb", None, None, refinement=True)
        group.roles = {"primary": 1, "left": 0, "right": 2}
        with patch("voter_target.wire.connect") as connect, patch("voter_target.wire.observe", return_value={"ok": 1}):
            group.fixture(model.configure(model.POINT, True))
            self.assertEqual(group.armed, {model.POINT})
            group.close()
            self.assertFalse(group.armed)
            self.assertEqual([call.args for call in connect.call_args_list], [(21001,), (21001,)])
