from copy import deepcopy
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from mongo80 import selection_prose as model
from mongo80.terms import Violation
import selection_target as target


class RouterSelectionTests(unittest.TestCase):
    def test_pool_warmup_on_both_routers(self):
        roster = target.Saturation((1, 2))
        for address in (1, 2):
            for i in range(10):
                roster.connection("connectionReadyEvent", SimpleNamespace(address=address, connection_id=i))
        self.assertEqual(roster.wait(10), [10, 10])
        roster.connection("connectionClosedEvent", SimpleNamespace(address=1, connection_id=0))
        roster.connection("poolClearedEvent", SimpleNamespace(address=2))
        self.assertEqual(list(map(len, roster.ready.values())), [9, 0])

    def test_only_exact_find_events_count(self):
        req = model.program().steps[0].request
        events = [(1, req["database"], "find", req["collection"], {})]
        self.assertEqual(target.distribution((1, 2), events, 1, req), {"first": 1, "second": 0, "total": 1})
        for invalid in (events * 2, [(3, *events[0][1:])], [(*events[0][:-1], {"x": 1})]):
            with self.assertRaises(Violation):
                target.distribution((1, 2), invalid, 1, req)

    def test_counts_reconciled_to_successful_steps_and_actual_delay_entries(self):
        p = model.program()
        observed = [(p.name, 1, p.steps[0])]
        row = {"history": p.name, "ready": [10, 10], "entries": 24,
               "delayed": {"total": 100, "first": 24, "second": 76},
               "ordinary": {"total": 1000, "first": 400, "second": 600}}
        self.assertEqual(target.summarize([row], observed), [row])
        for records in ([], [row, row], [{**row, "entries": 23}], [{**row, "ready": [10, 9]}]):
            with self.assertRaises(ValueError):
                target.summarize(records, observed)
        for key, first, second in (("delayed", 25, 75), ("ordinary", 399, 601),
                                   ("ordinary", 500, 499), ("ordinary", 500.0, 500)):
            modified = deepcopy(row)
            if key == "delayed":
                modified["entries"] = first
            modified[key].update(first=first, second=second)
            with self.assertRaises(ValueError):
                target.summarize([modified], observed)

    def test_never_use_an_unregistered_schedule(self):
        from dataclasses import replace
        import helper_target
        plan = model.program()
        step, = plan.steps
        for key, value in (("threads", 11), ("filter", {"a": 1}), ("delayed", 20), ("ordinary", 200)):
            new = replace(step, request={**step.request, key: value})
            with patch("selection_target.observe") as observer, self.assertRaises(ValueError):
                helper_target.observe((1, 2), replace(plan, steps=(new,)))
            observer.assert_not_called()
