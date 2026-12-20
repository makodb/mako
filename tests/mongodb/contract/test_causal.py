import unittest

import contract  # Set the pinned specification path before importing its terms.
from mongo80.causal import Clock
from mongo80.terms import Binary, Bind, Kind, Long, Ref, TimeFloor, Timestamp, Violation, check
import run


def reply(time):
    return {"operationTime": time, "$clusterTime": {
        "clusterTime": time, "signature": {"hash": Binary(b"x"), "keyId": Long(1)}}}


class CausalTests(unittest.TestCase):
    def test_order_checks_both_timestamp_components_and_binding_scope(self):
        previous = Timestamp(2**33 - 1)
        pattern = Bind("new", TimeFloor(Ref("old")))
        self.assertEqual(list(contract.handles(pattern)), [Ref("old"), pattern])
        for value in (previous, Timestamp(2**33)):
            env = {"old": previous}
            check(pattern, value, env)
            self.assertEqual(env["new"], value)
        for value, env in ((Timestamp(previous.value - 1), {"old": previous}),
                           (Long(2**33), {"old": previous}), (previous, {}),
                           (previous, {"old": Timestamp(0)})):
            with self.assertRaises(Violation):
                check(pattern, value, env)
            self.assertNotIn("new", env)

    def test_both_metadata_fields_are_mandatory_and_atomic(self):
        clock, env = Clock(), {}
        self.assertEqual(clock.concern(), {})
        first = clock.observe()
        document = reply(Timestamp(2**32))
        for bad in ({}, {"operationTime": Timestamp(2**32)},
                    {**document, "$clusterTime": {"clusterTime": Timestamp(2**32)}},
                    {**document, "operationTime": Long(2**32)}):
            with self.assertRaises(Violation):
                check(first, bad, env)
            self.assertFalse(env)
        check(first, document, env)
        self.assertEqual(clock.concern(), {"readConcern": {"afterClusterTime": clock.operation}})
        self.assertEqual(clock.concern(level="majority", enabled=False), {"readConcern": {"level": "majority"}})
        second = clock.observe()
        for field in ("operationTime", "$clusterTime"):
            bad = {**document, field: reply(Timestamp(1))[field]}
            with self.assertRaises(Violation):
                check(second, bad, env)
            self.assertEqual(len(env), 2)

    def test_acknowledged_error_still_advances_the_next_bound(self):
        plan = run.selected("causal", "sessions-causal_error")[-1]
        failure = next(s for s in plan.steps if "writeErrors" in s.expect.fields)
        read = next(s for s in plan.steps if s.command == "find")
        self.assertEqual(failure.expect.fields["operationTime"].kind, Kind.LOGICAL_TIME)
        self.assertEqual(read.request["readConcern"],
                         {"level": "majority", "afterClusterTime": Ref("operation1")})

    def test_getter_tracks_time_even_when_causal_consistency_is_disabled(self):
        for mode in (None, False):
            plan = run.selected("causal", f"driver-causal_{mode}_False")[-1]
            write = next(s for s in plan.steps if s.command == "insert")
            read = next(s for s in plan.steps if s.command == "find")
            cmd = read.expect.fields["events"][0]["command"].fields
            bound = write.expect.fields["clocks"][-1]["operationTime"]
            self.assertEqual(bound.name, "operation1")
            rc = {"level": "majority"}
            if mode is None:
                rc["afterClusterTime"] = Ref(bound.name)
            self.assertEqual(cmd["readConcern"], rc)
            self.assertEqual(len(read.expect.fields["clocks"]), 3)
            self.assertIn("readConcern", read.expect.fields["events"][1]["command"].absent)
