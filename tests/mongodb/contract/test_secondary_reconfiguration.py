"""Check the unmodified proposal and the revision installed after force."""

from dataclasses import replace
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import contract
import driver
import ledger
import option_evidence
import run
from mongo80 import replica, secondary_reconfiguration as model
from mongo80.terms import Long, Unsupported, Violation, check, resolve


class SecondaryReconfigurationTests(unittest.TestCase):
    def test_stop_only_after_primary_readiness_on_each_registered_path(self):
        member = SimpleNamespace(profile="replica", port=27121)
        with patch.object(run.wire, "connect") as opened, patch.object(run.wire, "exchange") as send:
            for driver_case in (True, False):
                for plan in model.histories(driver=driver_case):
                    self.assertEqual(plan.steps[-1].command, "replSetFreeze")
                    run.settle_stepdown(member, plan)
                    opened.assert_called_with(member.port)
                    send.assert_called_with(opened.return_value.__enter__.return_value, 1,
                                            replica.bootstrap().steps[1], {"member": "localhost:27121"})
                    with self.assertRaisesRegex(ValueError, "unregistered"):
                        run.settle_stepdown(member, replace(plan, steps=plan.steps[:-1]))
                    run.settle_stepdown(SimpleNamespace(profile="router"), plan)
            self.assertEqual(send.call_count, 4)

    def test_two_proposals_differ_only_by_the_boolean(self):
        wire = list(model.histories(driver=False))
        clients = list(model.histories(driver=True))
        _, manual = ledger.options(wire)
        data = option_evidence.planned({"replSetReconfig": manual["replSetReconfig"]}, wire)
        self.assertEqual([r["path"] for r in data["options"] if "valuePair" in r], ["force"])
        env = {"version": 44, "member": "localhost:22855"}
        for term, plan, client in zip((False, True), wire, clients, strict=True):
            self.assertIn(client.name, driver.ADMIN_CONFIGS)
            cmds = [s for s in plan.steps if s.command == "replSetReconfig"]
            reject, accept = [resolve(s.request, env) for s in cmds]
            self.assertIs(reject["force"], False)
            self.assertIs(accept["force"], True)
            self.assertEqual(accept, {**reject, "force": True})
            proposal = accept["replSetReconfig"]
            self.assertEqual(proposal["version"], 45)
            self.assertEqual(proposal.get("term"), 55 if term else None)
            self.assertEqual(proposal["members"][0]["host"], env["member"])
            calls = [s for s in client.steps if s.command == "replSetReconfig"]
            for request, call in zip((reject, accept), calls, strict=True):
                self.assertEqual(resolve(call.request["command"], env),
                                 {k: v for k, v in request.items() if k != "$db"})
                self.assertEqual(call.expect.fields["success"], request["force"])
            self.assertEqual(calls[0].expect.fields["error"].fields["code"], 10107)
        with self.assertRaises(Unsupported):
            model.history(term=55)

    def test_one_higher_revision_persists_with_no_term(self):
        steps = model.history(term=True).steps
        first, again = [s.expect.fields["config"] for s in steps if model.INSTALLED in s.rules]
        initial = {"version": 44, "member": "localhost:22855"}
        member = {"_id": 0, "host": initial["member"], "arbiterOnly": False, "buildIndexes": True,
                  "hidden": False, "priority": 1.0, "secondaryDelaySecs": 0, "votes": 1, "tags": {"region": "east"}}
        base = {"_id": replica.SET_NAME, "version": 12345, "members": [member], "protocolVersion": 1,
                "writeConcernMajorityJournalDefault": True}
        for changed in ({"version": 44}, {"version": 45}, {"version": Long(12345)}, {"term": 55},
                        {"term": -1}, {"members": [{**member, "tags": {}}]}):
            with self.assertRaises(Violation):
                check(first, {**base, **changed}, dict(initial))
        env = dict(initial)
        check(first, base, env)
        check(again, base, env)
        with self.assertRaises(Violation):
            check(again, {**base, "version": base["version"] + 1}, env)

    def test_reject_missing_secondary_check(self):
        for d in False, True:
            p = next(model.histories(driver=d))
            for i in (4, 6):
                altered = replace(p, steps=p.steps[:i] + p.steps[i+1:])
                with self.assertRaisesRegex(ValueError, "secondary reconfiguration"):
                    contract.validate([altered], {}, "client" if d else "wire")
                if d:
                    with self.assertRaisesRegex(ValueError, "single-voter"):
                        driver.live_admin_config(None, 22551, altered, {})
