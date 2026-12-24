"""A preconfigured, owned candidate requires an independent process lifetime."""

from contextlib import contextmanager, nullcontext
from dataclasses import replace
from pathlib import Path
from unittest.mock import Mock, patch
import unittest

import contract
import run
import targets
import wire
from mongo80 import owners, replica, shard_admission as admission
from mongo80.terms import Violation, check


class ShardAdmission(unittest.TestCase):
    def test_own_cluster_for_every_candidate(self):
        setup, *plans = admission.histories()
        groups = list(run.deployments([setup, *plans]))
        self.assertEqual(len(groups), len(admission.CASES))
        for item, (profile, cases) in zip(plans, groups, strict=True):
            self.assertEqual(profile, replica.CANDIDATE)
            self.assertEqual(cases, [setup, item])
        with self.assertRaisesRegex(ValueError, "candidate"):
            list(run.deployments([plans[0]]))

    def test_only_the_registered_transition_sequence_is_permitted(self):
        plan = admission.program("restore")
        book = contract.rulebook()
        rules = {r: book[r] for step in plan.steps for r in step.rules}
        contract.validate([plan], rules)
        i = next(i for i, s in enumerate(plan.steps) if isinstance(s, admission.ChangeRole))
        step = plan.steps[i]
        for bad in (replace(step, to_shard=False), replace(step, request={"hello": 0, "$db": "admin"})):
            altered = replace(plan, steps=(*plan.steps[:i], bad, *plan.steps[i+1:]))
            with self.assertRaisesRegex(ValueError, "prospective shard"):
                contract.validate([altered], rules)

    def test_conflicts_precede_admission_and_rollback_is_checked(self):
        for name, (_, _, fix) in admission.CASES.items():
            plan = admission.program(name)
            attempts = [s for s in plan.steps if s.command == "addShard"]
            self.assertEqual([s.expect.fields["ok"].value for s in attempts], [0, 1] if fix else [1])
            if fix:
                i = plan.steps.index(attempts[0])
                self.assertEqual(plan.steps[i+1].command, "listShards")
                self.assertEqual(plan.steps[i+2], owners.identity(False))
                self.assertEqual(attempts[0].request, attempts[1].request)
            self.assertEqual(plan.steps[-2], owners.identity(True))
            toggles = [s.to_shard for s in plan.steps if type(s) is admission.ChangeRole]
            self.assertEqual(toggles, [True, False, True] if fix == "candidate" else [True])

    def test_replica_default_is_distinct_from_implicit_policy(self):
        address = "localhost:28111"
        env = {owners.HOST.name: address}
        regular = {"ok": 1, "setName": owners.SET, "hosts": [address], "me": address, "primary": address,
                   "isWritablePrimary": True}
        shard = {**regular, "isImplicitDefaultMajorityWC": True}
        for candidate, concern, expected in ((False, admission.ONE, regular), (True, None, shard),
                                             (True, admission.JOURNAL, {**shard, "cwwc": admission.JOURNAL})):
            step = admission.greeting(candidate, concern)
            check(step.expect, expected, env)
            for wrong in ({**expected, "cwwc": admission.NO_JOURNAL},
                          {**expected, "isImplicitDefaultMajorityWC": False},
                          {**expected, "configsvr": 2}):
                with self.assertRaises(Violation):
                    check(step.expect, wrong, env)
        with self.assertRaises(Violation):
            check(admission.greeting(True, admission.ONE).expect, shard, env)

    def test_role_change_keeps_data_and_address_and_checks_clean_exit(self):
        d = targets.Deployment("mongodb", Path("mongod"), Path("private"), replica.CANDIDATE)
        d.endpoint = targets.Endpoint(Mock(), 28001, router_port=28002)
        d.shard_stack = d.stack.enter_context(targets.ExitStack())
        d.candidate_in_shard_mode = False
        history = []

        @contextmanager
        def server(target, binary, folder, profile, port, *, peer_port, data_member, unconverted):
            self.assertEqual((target, folder, profile, port, peer_port, data_member),
                             ("mongodb", Path("private/shard"), replica.CANDIDATE, 28003, 28001, True))
            member = targets.Endpoint(Mock(returncode=None), port)
            history.append(("replica" if unconverted else "shard", port))
            try:
                yield member
            finally:
                member.proc.returncode = 0
                history.append(("closed", port))

        d.shard = targets.Endpoint(Mock(returncode=0), 28003)
        with patch.object(targets, "server", server):
            d.change_candidate(True)
            with self.assertRaises(ValueError):
                d.change_candidate(True)
            d.change_candidate(False)
            self.assertEqual(d.data_port, 28003)
            d.stack.close()
        self.assertEqual(history, [("shard", 28003), ("closed", 28003), ("replica", 28003), ("closed", 28003)])
        d.shard = targets.Endpoint(Mock(returncode=1), 28003)
        with self.assertRaisesRegex(targets.StartupError, "cleanly"):
            d.change_candidate(True)

    def test_restart_only_on_requested_data_steps(self):
        plan = admission.program("restore")
        deployment = Mock(profile=replica.CANDIDATE, port=28001, router_port=28002, data_port=28003)
        with patch.object(wire, "connect", side_effect=nullcontext), patch.object(wire, "exchange") as send:
            run.execute("mongodb", [plan], deployment, run.empty_counts(), None)
        self.assertEqual([args.args[0] for args in deployment.change_candidate.call_args_list], [True, False, True])
        self.assertEqual([call.args[0] for call in send.call_args_list],
                         [28003 if isinstance(s, owners.DataStep) else 28002 for s in plan.steps])
