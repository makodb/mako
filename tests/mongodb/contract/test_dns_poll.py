import unittest

import contract
from mongo80 import dns_poll as model
from mongo80.terms import Unsupported, Violation, check
import sources


class DnsPollTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = sources.rows("dns_polling")
        cls.zone = {r["owner"]: r["answers"] for r in sources.rows("dns_zone")}
        cls.plans = model.histories(cls.rows, cls.zone)

    def test_published_deltas_and_non_callback_scope(self):
        self.assertEqual(self.plans, contract.local_cases()[model.SUITE])
        self.assertEqual([r["case"] for r in self.rows], list(range(1, 16)))
        self.assertEqual([p.name for p in self.plans[:13]], [f"dns_poll_{n}" for n in range(1, 14)])
        self.assertEqual(sum(len(p.steps) for p in self.plans), 58)
        for n, ports in {1: [17, 18, 19], 2: [17], 3: [17, 19], 4: [19], 5: [19, 20],
                         9: [17], 10: [17, 19, 20], 11: [19, 20], 13: [19, 20]}.items():
            result = self.plans[n - 1].steps[1].expect.fields["seeds"]
            check(result, [f"localhost.test.build.10gen.cc:270{p}" for p in reversed(ports)], {})
        with self.assertRaises(Unsupported):
            model.published(self.rows[1], [])

    def test_random_host_retains_survivor(self):
        choices = model.roster(["a", "b"], ["a", "c", "d"], 2)
        check(choices, ["c", "a"], {})
        check(choices, ["a", "d"], {})
        for wrong in (["c", "d"], ["a"], ["a", "b"], ["a", "c", "d"], ["a", "a"]):
            with self.assertRaises(Violation):
                check(choices, wrong, {})
        check(model.roster(["b"], ["a", "b"], 1), ["b"], {})
        check(model.roster(["a"], [], 1), ["a"], {})

    def test_elapsed_time_failure_and_recovery(self):
        for plan in self.plans[5:8]:
            start, fail, retry, _ = plan.steps
            self.assertEqual(fail.expect.fields["seeds"], start.expect.fields["seeds"])
            self.assertEqual(fail.expect.fields["interval"], model.HEARTBEAT)
            self.assertEqual(retry.expect.fields["interval"], 90000)
            self.assertEqual(len(retry.expect.fields["seeds"].members), 1)
        probes = self.plans[-2].steps[1:-1]
        self.assertEqual([s.expect.fields["interval"] for s in probes], [86400000, 60000, 60000, 75000])
        self.assertEqual([len(s.expect.fields["lookups"]) for s in probes], [0, 1, 0, 1])

    def test_no_rescan_in_replica_set_or_load_balanced_mode(self):
        for i, name in ((8, "LoadBalanced"), (13, "ReplicaSetNoPrimary"), (14, "Unknown")):
            start, scan, _ = self.plans[i].steps
            self.assertFalse(scan.request["sharded"])
            self.assertEqual(scan.expect.fields["topology"], name)
            if name == "Unknown":
                self.assertEqual(scan.expect.fields["lookups"], [start.request["service"]])
            else:
                self.assertEqual(scan.expect.fields["lookups"], [])
                self.assertEqual(scan.expect.fields["seeds"], start.expect.fields["seeds"])
