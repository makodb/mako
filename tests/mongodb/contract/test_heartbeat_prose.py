from types import SimpleNamespace
import unittest

import heartbeat_target as target
from mongo80 import heartbeat_prose as model


class MonitoringProseTests(unittest.TestCase):
    def test_streaming_selections(self):
        programs = model.histories()[1:]
        self.assertEqual([p.steps[0].request["hosts"] for p in programs], [1, 1, 2])
        for p in programs:
            step, = p.steps
            request = step.request
            self.assertEqual(request["options"]["heartbeatFrequencyMS"], 500)
            self.assertEqual(request["options"]["appname"], request["install"]["data"]["appName"])
            self.assertEqual(request["install"]["data"]["failCommands"], ["hello"])
            self.assertEqual(request["install"]["data"]["blockTimeMS"], 500)
            with self.assertRaises(ValueError):
                target.observe((123,), {**request, "deadlineMS": 20000})

    def test_initial_start_precedes_tcp_and_connection_failure(self):
        program = model.startup()
        step, = program.steps
        planned = [(program.name, 1, step)]
        sample = target.measurement(program, dict(step.expect))
        self.assertEqual(target.summarize([sample], planned), [sample])
        sample["sample"]["prefix"] = ["connected", "started", "hello", "failed"]
        with self.assertRaises(ValueError):
            target.summarize([sample], planned)

    def test_retain_interval_samples_for_each_router(self):
        samples = target.Samples(("one", "two"))
        samples.arrivals.update(one=[0, 500000000, 1001000000], two=[0, 499000000, 999000000])
        samples.rtts.update(one=[50, 92], two=[32])
        intervals, minimum = samples.baseline()
        self.assertEqual(intervals, [[500000, 501000], [499000, 500000]])
        self.assertEqual(minimum, 32)
        client = SimpleNamespace(topology_description=SimpleNamespace(
            server_descriptions=lambda: {"one": SimpleNamespace(round_trip_time=0.251)}))
        self.assertEqual(target.description(client, "one"), 251000)
        self.assertEqual(target.description(client, "two"), 0)

    def test_record_rejects_missing_heartbeat_or_rtt_deadline(self):
        program = model.histories()[1]
        planned = [(program.name, 1, program.steps[0])]
        data = {"find": True, "install": {"count": 5}, "off": {"count": 8},
                "intervalsUS": [[500000, 500001]], "initialUS": 100, "descriptionMinUS": 97,
                "delayedUS": 250001, "elapsedUS": 10000000}
        record = target.measurement(program, data)
        self.assertEqual(target.summarize([record], planned)[0]["sample"]["entries"], 3)
        for key, value in (("entries", 0), ("elapsedUS", 10000001), ("descriptionMinUS", 0),
                           ("initialUS", 250001), ("delayedUS", 250000), ("intervalsUS", [[500000]]),
                           ("intervalsUS", [[500000, 1000001]])):
            with self.assertRaises(ValueError):
                target.summarize([{**record, "sample": {**record["sample"], key: value}}], planned)
        for missing in ([], [record, record]):
            with self.assertRaises(ValueError):
                target.summarize(missing, planned)
