import unittest

from mongo80 import replica, status_options as status
from mongo80.terms import Long, Millis, Violation, check


class StatusProjection(unittest.TestCase):
    def setUp(self):
        self.identity = {"ok": 1, "pid": Long(1), "host": "local", "process": "store", "version": "8.0",
                         "uptime": 0.25, "uptimeMillis": Long(250), "localTime": Millis(1000)}
        self.planner = dict.fromkeys(status.COUNTERS, Long(0))
        rows = [{"lowerBound": Long(bound), "count": Long(0)} for bound in (0, 8)]
        self.bins = dict.fromkeys(status.BINS, rows)
        self.complete = {**self.planner, "histograms": self.bins}
        self.metrics = {"query": {"multiPlanner": self.complete}}
        self.repl = {"hosts": ["local:1"], "me": "local:1", "primary": "local:1", "setName": replica.SET_NAME,
                     "isWritablePrimary": True, "secondary": False}

    def test_projection_preserves_selected_siblings(self):
        steps = status.plan(False).steps
        env = {}
        full = {**self.identity, "metrics": self.metrics, "locks": {}}
        check(steps[0].expect, full, env)
        check(steps[1].expect, self.identity, env)
        projected = {**self.identity, "metrics": {"query": {"multiPlanner": self.planner}}, "locks": {}}
        check(steps[2].expect, projected, env)
        check(steps[3].expect, full, env)
        check(steps[4].expect, self.identity, env)
        check(steps[5].expect, {**self.identity, "locks": {}}, env)
        for index, wrong in ((1, full), (2, full), (3, projected), (5, self.identity),
                             (6, {**full, "repl": self.repl}), (6, {**full, "pid": Long(2)})):
            with self.subTest(index=index), self.assertRaises(Violation):
                check(steps[index].expect, wrong, env)

    def test_histogram_and_counter_types(self):
        check(status.planning(True), self.metrics, {})
        for bins in ({"sbeMicros": []}, {"classicWorks": [{"count": Long(0), "lowerBound": Long(0)}]},
                     {"classicMicros": [{"count": Long(1), "lowerBound": Long(1)}] * 3}):
            planner = {**self.complete, "histograms": {**self.bins, **bins}}
            with self.assertRaises(Violation):
                check(status.planning(True), {"query": {"multiPlanner": planner}}, {})
        for count in (0, Long(-1), False):
            with self.assertRaises(Violation):
                check(status.planning(False), {"query": {"multiPlanner": {**self.planner, "classicCount": count}}}, {})

    def test_replica_uses_its_bound_address(self):
        steps = status.plan(True).steps
        env = {"member": "local:1"}
        member = {**self.identity, "repl": self.repl}
        check(steps[0].expect, {**member, "metrics": self.metrics, "locks": {}}, env)
        check(steps[-2].expect, member, env)
        for fields in ({"primary": "foreign"}, {"secondary": True}, {"hosts": []}, {"setName": "other"}):
            with self.assertRaises(Violation):
                check(steps[-2].expect, {**member, "repl": {**self.repl, **fields}}, env)
