from contextlib import ExitStack
from io import BytesIO
import os
from pathlib import Path
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import contract
import commit_boundaries as controls
import targets
from mongo80 import owners, transfer_restart as model
from mongo80.terms import Unsupported, Violation


def child(stack, messages):
    reader, writer = os.pipe()
    with os.fdopen(writer, "wb", buffering=0) as output:
        for stage in messages:
            output.write(f"MAKO_COMMIT_BOUNDARY={stage}\n".encode())
    stream = stack.enter_context(os.fdopen(reader, "rb", buffering=0))
    return SimpleNamespace(stdout=stream, stdin=BytesIO())


class CommitBoundaries(unittest.TestCase):
    def test_both_transfers_use_published_histories(self):
        setup, cases, hashes, _ = controls.locked_plans()
        self.assertEqual(len(cases), 2)
        self.assertEqual(set(hashes), {setup.name, *(p.name for p in cases)})
        with patch.object(contract, "compile_plans", return_value=[setup, cases[0]]):
            with self.assertRaisesRegex(ValueError, "zero-delay transfers"):
                controls.locked_plans()

    def test_only_release_earlier_barriers(self):
        for index, stage in enumerate(model.BOUNDARIES):
            with ExitStack() as stack:
                proc = child(stack, model.BOUNDARIES)
                seen = controls.wait_for_stage(proc, stage)
                self.assertEqual(seen, model.BOUNDARIES[:index+1])
                self.assertEqual(proc.stdin.getvalue(), b"+" * index)

    def test_missing_out_of_order_and_repeated_notifications_fail_closed(self):
        for stages in ((), ("decided",), ("prepared", "confirmed"), ("prepared", "prepared")):
            with self.assertRaises(Unsupported):
                model.expected_after(stages)
            with ExitStack() as stack, self.assertRaises(targets.StartupError):
                controls.wait_for_stage(child(stack, stages), "confirmed")
        with self.assertRaises(Unsupported):
            model.expected_after(list(model.BOUNDARIES))
        with self.assertRaises(ValueError):
            controls.wait_for_stage(None, "other")

    def test_snapshot_and_evidence_must_agree(self):
        plan = model.interrupted(owners.SHARD, 0)
        for index, stage in enumerate(model.BOUNDARIES):
            seen = model.BOUNDARIES[:index+1]
            outcome = "transferred" if index else "unchanged"
            other = "unchanged" if index else "transferred"
            record = {"history": plan.name, "delayMS": 0, "outcome": outcome}
            self.assertEqual(controls.check(stage, plan, seen, [record]), outcome)
            for stats in ([], [record, record], [{**record, "delayMS": 2}],
                          [{**record, "outcome": other}], [{**record, "history": "unknown"}]):
                with self.assertRaises(Violation):
                    controls.check(stage, plan, seen, stats)
            with self.assertRaises(Violation):
                controls.check(model.BOUNDARIES[index - 1], plan, seen, [record])

    def test_only_first_coordinator_uses_the_probe_and_only_once(self):
        regular, special = Path("production"), Path("test")
        pair = controls.Pair(regular, special, None, "prepared")
        self.assertEqual(pair._config_program(None), special)
        self.assertEqual(pair._config_program(20519), regular)
        self.assertEqual(pair.binary, regular)
        with self.assertRaises(ValueError):
            pair.reopen()
        with ExitStack() as stack, patch.object(targets.Deployment, "reopen") as interrupt:
            pair.endpoint = targets.Endpoint(child(stack, ("prepared",)), 30001)
            pair.reopen(interrupting_commit=True)
            with self.assertRaises(ValueError):
                pair.reopen(interrupting_commit=True)
            interrupt.assert_called_once_with(interrupting_commit=True)
        for binary, phase in ((regular, "prepared"), (special, "unknown")):
            with self.assertRaises(ValueError):
                controls.Pair(regular, binary, None, phase)
        with self.assertRaises(ValueError):
            targets.build_mako(True, True, boundaries=True)
