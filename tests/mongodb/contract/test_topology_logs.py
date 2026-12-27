from dataclasses import replace
import unittest

import contract
import driver
import published_topology
import sources
from mongo80 import command_logs as log, topology_events as events, topology_logs as model
from mongo80.terms import Long, ObjectId, Violation, check


class TopologyLogs(unittest.TestCase):
    def test_published_log_claims_are_scoped_to_each_message(self):
        plans = contract.compile_plans("topology-logs")
        self.assertEqual(list(plans), model.histories())
        names = {p.name for p in plans}
        matched = set()
        for row, assertions in zip(sources.rows("unified"), sources.rows("assertions"), strict=True):
            if row.get("history") not in names:
                continue
            matched.add(row["history"])
            for site in assertions["sites"]:
                supplemental = row["testIndex"] == 1 and (site["kind"] == "expectLogMessages" or
                    site["kind"] == "messages" and ("standalone" in row["suite"] or not site["path"].endswith("/0")))
                self.assertEqual(site["status"], "modeled")
                self.assertEqual(site.get("basis") == "driverLogs", supplemental)
        self.assertEqual(matched, names)

    def test_lifecycle_joins_callback_identity_and_checks_stop_sequence(self):
        for suite in events.PROFILES:
            plan = model.lifecycle(suite)
            final = plan.steps[-1]
            calls = [row["calls"] for row in final.expect.fields["logs"]]
            self.assertEqual(calls[0][model.GET_MESSAGE], model.OPEN)
            self.assertEqual(calls[-1][model.GET_MESSAGE], model.CLOSE)
            self.assertEqual(sum(row[model.GET_MESSAGE] == model.LEAVE for row in calls),
                             {"standalone": 1, "sharded": 2, "replicaset": 3}[suite])
            oid = ObjectId(b"x" * 12)
            env = {"topology": oid}
            data = {"message": model.OPEN, "topologyId": oid}
            check(calls[0][log.DATA], data, env)
            with self.assertRaises(Violation):
                check(calls[0][log.DATA], {**data, "topologyId": ObjectId(b"y" * 12)}, env)
            with self.assertRaises(ValueError):
                published_topology.audit_log({"component": "topology", "level": "debug",
                                               "data": {"message": model.CLOSE}}, final.expect.fields["logs"][0])

    def test_filter_excludes_only_identified_debug_messages(self):
        def entry(name, level="Debug", component="topology"):
            return {"calls": {log.LEVEL: level, log.COMPONENT: component, model.GET_MESSAGE: name}}
        rows = [entry(model.SUCCESS), entry(model.SUCCESS, "Warning"), entry(model.SUCCESS, component="other"),
                entry(model.CHANGE), entry(model.CHANGE)]
        record = {"logs": rows}
        driver.project_topology(model.lifecycle("standalone").steps[-1], record)
        self.assertEqual(record["logs"], rows[1:])
        record = {"logs": [entry(model.OPEN), entry(model.START), entry(model.SUCCESS), entry(model.START)]}
        driver.project_topology(model.successful("standalone").steps[-1], record)
        self.assertEqual(record["logs"], [entry(model.START), entry(model.SUCCESS)])

    def test_heartbeats_keep_required_fields_and_optional_id_types(self):
        plan = model.successful("replicaset")
        wait, close = plan.steps[-2:]
        with self.assertRaises(Violation):
            check(wait.expect.fields["matchedBeats"], [True, False], {})
        data = close.expect.fields["logs"][1]["calls"][log.DATA]
        oid = ObjectId(b"a" * 12)
        record = {"message": model.SUCCESS, "topologyId": oid, "serverHost": "localhost", "serverPort": 1234,
                  "durationMS": 1.5, "awaited": False, "reply": '{"ok":1}'}
        check(data, record, {"monitor": oid})
        check(data, {**record, "serverConnectionId": Long(7)}, {"monitor": oid})
        for delta in ({"driverConnectionId": False}, {"serverConnectionId": "id"}, {"durationMS": -0.01},
                      {"serverPort": 0}, {"awaited": 0}, {"reply": ""}):
            with self.assertRaises(Violation):
                check(data, {**record, **delta}, {"monitor": oid})

    def test_filters_are_part_of_the_frozen_schedule(self):
        plan = model.lifecycle("sharded")
        last = plan.steps[-1]
        altered = replace(last, request={**last.request, "ignoreMessages": [model.CHANGE]})
        modified = replace(plan, steps=(*plan.steps[:-1], altered))
        with self.assertRaises(ValueError):
            contract.validate([modified], contract.rulebook(), "client")
        with self.assertRaises(ValueError):
            driver.connection_string((11001, 11002), modified, None)
