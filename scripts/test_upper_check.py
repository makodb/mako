"""Exercise the upper scheduler and the real proof inventory without Verus."""
from contextlib import redirect_stdout
from functools import partial
import io
import os
import re
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import patch

import upper_check as upper


class UpperScheduler(unittest.TestCase):
    def test_entire_proof_plan_once(self):
        # The inventory module requires an executable at import. Substitute
        # only for discovery, then record the inputs at the verifier boundary.
        with patch.dict(os.environ, VERUS_PATH=sys.executable):
            import shard_host_core_proof as host
            import upper_protocol_proof as core

        calls = []
        roots = {}

        def record(name, entry, cwd=upper.ROOT, reject=False, module=None, function=None,
                   minimum=1, threads=1):
            self.assertTrue((cwd/entry).is_file())
            if reject:
                self.assertTrue(module and function)
                self.assertNotEqual(cwd, upper.ROOT)
            if module in core.CONTROL_IMPORTS:
                root = (cwd/entry).read_text()
                self.assertIn(f'pub mod {module};', root)
                if entry == 'src/mod.rs':
                    self.assertIn('#![forbid(unsafe_code)]', root)
                self.assertEqual(roots.setdefault(module, root), root)
            self.assertEqual(threads, budgets[name])
            calls.append((name, reject, minimum))

        before = upper.source_inputs()
        steps = list(upper.verification_steps(8, host, core, record,
                                              lambda: calls.append(('scenarios', False, 0))))
        names = [step.name for step in steps]
        budgets = {step.name: step.cpus for step in steps}
        self.assertEqual(len(names), len(set(names)))
        self.assertEqual((names[0], steps[0].cpus), ('production-sharding', 6))
        self.assertEqual([s.name for s in steps if s.during_load], names[1:5])
        four = list(upper.verification_steps(4, host, core, record, lambda: None))
        self.assertEqual([step.name for step in four], names)
        self.assertEqual(four[0].cpus, 3)
        self.assertIn('scenarios', names)
        upper.schedule(steps, 8, lambda: None)
        self.assertCountEqual(names, [name for name, _, _ in calls])
        positives = {name: minimum for name, reject, minimum in calls if not reject}
        for name, minimum in {
            'production-sharding': 1654, 'storage-host-core': 40,
            'distributed-sto-decisions': 167, 'historical-scalar-coordinator': 10,
            'raft-log-retention': 23, 'historical-version-policy': 55, 'resumable-bootstrap': 38,
        }.items():
            self.assertGreaterEqual(positives[name], minimum)
        regular = {name for name, reject, _ in calls if reject}
        self.assertGreaterEqual(len(regular), 276)
        split = len(calls)
        extended = list(upper.verification_steps(4, host, core, record, self.fail, extended_controls=True))
        budgets = {step.name: step.cpus for step in extended}
        self.assertEqual(len(extended), len(budgets))
        upper.schedule(extended, 4, lambda: None)
        self.assertCountEqual(budgets.keys(), [name for name, _, _ in calls[split:]])
        repeated = {name: minimum for name, reject, minimum in calls[split:] if not reject}
        for name in ('resumable-bootstrap', 'raft-log-retention'):
            self.assertEqual(repeated[name], positives[name])
        self.assertEqual(roots.keys(), core.CONTROL_IMPORTS.keys())
        self.assertEqual({name for name in repeated if name.startswith('original-')},
                         {'original-' + name for name in roots})
        crashes = {name for name, reject, _ in calls[split:] if reject}
        self.assertFalse(regular & crashes)
        self.assertGreaterEqual(sum(name.startswith('bootstrap prefix ') for name in crashes), 20)
        checkpoint = {name for name, _, _, _, module, function in core.CONTROLS
                      if module == 'retention' and function in ('checkpoint_replay', 'checkpoint_crash_prefix')}
        self.assertGreaterEqual(len(checkpoint), 13)
        self.assertEqual(crashes, checkpoint | {'bootstrap prefix ' + c[2] for c in core.PREFIX_CONTROLS})
        self.assertTrue({c[0] for c in core.CONTROLS} <= regular | crashes)
        self.assertGreaterEqual(sum(reject for _, reject, _ in calls), 309)
        self.assertGreaterEqual(sum(reject and not name.startswith('bootstrap prefix ')
                                    for name, reject, _ in calls), 289)
        self.assertGreaterEqual(sum(reject and name.startswith('bootstrap prefix ')
                                    for name, reject, _ in calls), 20)
        self.assertEqual(before, upper.source_inputs())

    def test_control_root_preserves_the_selected_declaration(self):
        with patch.dict(os.environ, VERUS_PATH=sys.executable):
            import upper_protocol_proof as core
        from ci.select_gates import select
        for target in ('epoch_admission', 'transaction_range_bridge'):
            for module in (target, *core.CONTROL_IMPORTS[target].split()):
                path = f'src/cluster/{module}.rs'
                if (upper.ROOT/path).is_file():
                    self.assertTrue(select([path])['extended'], path)
        selected = '#![forbid(unsafe_code)]\n#[cfg(test)]\n#[path = "actual.rs"]\npub mod bootstrap_core;\n'
        other = '#[path = "other.rs"]\npub mod other;\n'
        self.assertEqual(core.control_root(selected + other, 'bootstrap_core'), selected)
        for invalid in (other, selected + selected):
            with self.assertRaises(RuntimeError):
                core.control_root(invalid, 'bootstrap_core')

    def test_bootstrap_publication_cut_numbers(self):
        # bootstrap_prefix.rs counts the real named cuts from one. Revisit
        # the durable projection when a new write moves an authority edge.
        test = (upper.ROOT/'crates/mako-rocksdb/tests/journal/bootstrap.rs').read_text()
        cuts = []
        for group in ('CONTROLLER', 'GENERATION', 'SELECTOR', 'ALLOCATION', 'JOURNAL'):
            array = re.search(rf'const {group}_CUTS: .*?= &\[(.*?)\];', test, re.S)
            self.assertIsNotNone(array)
            cuts.extend(re.findall(r'"([^"]+)"', array[1]))
        self.assertEqual(len(cuts), 48)
        self.assertEqual(len(set(cuts)), 48)
        for ordinal, name in [(8, 'marker-renamed'), (17, 'data-id'), (22, 'selector-renamed'),
                              (28, 'schema'), (33, 'bootstrap.allocation-renamed'), (38, 'store/header'),
                              (45, 'store/renamed'), (48, 'bootstrap.allocation-removed')]:
            self.assertEqual(cuts[ordinal-1], name)

    def test_loads_overlap_only_in_the_first_wave(self):
        start = threading.Barrier(4, timeout=5)
        completed = []
        refilled = threading.Event()

        def sharding():
            start.wait()
            self.assertTrue(refilled.wait(5))

        def load(number):
            start.wait()
            completed.append(number)

        def refill():
            # Three CPUs remain reserved for the full proof. Even another
            # sharding control must wait for a free slot after startup.
            self.assertCountEqual(completed, range(3))
            refilled.set()

        steps = [upper.Step('production-sharding', sharding, 3)]
        steps.extend(upper.Step(str(i), partial(load, i), during_load=True) for i in range(3))
        steps.append(upper.Step('remaining', refill, during_load=True))
        upper.schedule(steps, 4, refilled.set)

    def test_refills_a_free_slot_while_first_step_is_busy(self):
        started = threading.Event()
        fast_done = threading.Event()
        released = threading.Event()
        slow_done = threading.Event()

        def slow():
            started.set()
            self.assertTrue(released.wait(5))
            slow_done.set()

        def fast():
            self.assertTrue(started.wait(5))
            fast_done.set()

        def refill():
            self.assertTrue(fast_done.is_set())
            released.set()

        upper.schedule([upper.Step('slow', slow, 3), upper.Step('fast', fast),
                        upper.Step('next', refill),
                        upper.Step('all four', lambda: self.assertTrue(slow_done.is_set()), 4)],
                       4, lambda: None)

    def test_control_that_verifies_fails_by_name(self):
        result = subprocess.CompletedProcess([], 0, 'verification results:: 1 verified, 0 errors')
        control = upper.Step('unrejected mutant', partial(upper.validate_proof, result, reject=True))
        stopped = threading.Event()
        with self.assertRaisesRegex(RuntimeError, 'unrejected mutant: expected semantic rejection'):
            upper.schedule([control], 1, stopped.set)
        self.assertTrue(stopped.is_set())

    def test_deadline_stops_a_command_and_keeps_its_log(self):
        with tempfile.TemporaryDirectory() as tmp, redirect_stdout(io.StringIO()):
            output = Path(tmp)
            stages = []
            run = upper.Stages(output, os.environ, time.monotonic()+1, stages)
            command = [sys.executable, '-c', 'import time; print("started", flush=True); time.sleep(20)']
            with self.assertRaisesRegex(TimeoutError, 'stalled: upper wall deadline exhausted'):
                upper.schedule([upper.Step('stalled', partial(run, 'stalled', command))], 1, run.stop)
            self.assertFalse(run.active)
            self.assertEqual(len(stages), 1)
            self.assertEqual(stages[0]['exit'], -signal.SIGKILL)
            self.assertEqual((output/stages[0]['log']).read_text(), 'started\n')

    def test_failure_stops_both_groups_and_does_not_launch_pending_work(self):
        # Both commands leave a child holding the log open. The second
        # command exits first. Waiting for the first in input order would hang.
        program = """
import os, subprocess, sys, time
child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(20)'])
with open(sys.argv[1], 'w') as f:
    print(os.getpid(), child.pid, file=f)
if sys.argv[2] == 'broken':
    sys.exit(7)
time.sleep(20)
"""
        with tempfile.TemporaryDirectory() as tmp, redirect_stdout(io.StringIO()):
            output = Path(tmp)
            stages = []
            run = upper.Stages(output, os.environ, time.monotonic()+10, stages)

            def command(name):
                if name == 'broken':
                    until = time.monotonic()+5
                    while not (output/'slow').exists() or not (output/'slow').read_text().strip():
                        if time.monotonic() >= until:
                            self.fail('slow command did not start')
                        time.sleep(0.01)
                run(name, [sys.executable, '-c', program, str(output/name), name], machine=name == 'broken')

            later = threading.Event()
            steps = [upper.Step('slow', partial(command, 'slow')),
                     upper.Step('broken', partial(command, 'broken')), upper.Step('later', later.set)]
            with self.assertRaisesRegex(RuntimeError, 'broken'):
                upper.schedule(steps, 2, run.stop)
            self.assertFalse(later.is_set())
            self.assertEqual({s['name']: s['exit'] for s in stages},
                             {'slow': -signal.SIGKILL, 'broken': 7})
            self.assertFalse(run.active)
            for name in ('slow', 'broken'):
                for pid in map(int, (output/name).read_text().split()):
                    with self.assertRaises(ProcessLookupError):
                        os.kill(pid, 0)


if __name__ == '__main__':
    unittest.main()
