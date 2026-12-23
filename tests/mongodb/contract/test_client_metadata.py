import unittest

import contract
import client_frames
import contract_export
import sources
from mongo80 import client_metadata as model
from mongo80.terms import Violation, check
from test_client_compression import legacy


def greeting(**fields):
    client = {"driver": {"name": "mongoc", "version": "2.6.1"}, "os": {"type": "linux"}, **fields}
    return legacy({"isMaster": 1, "helloOk": True, "client": client})


def match(case, **fields):
    check(case.greeting(), client_frames.greeting(greeting(**fields), metadata=True), {})


CASES = {c.name: c for c in model.CASES}


class ClientMetadataTests(unittest.TestCase):
    def test_published_connection_does_not_change(self):
        row, = (r for r in sources.rows("unified") if r["suite"].startswith("mongodb-handshake/"))
        case = model.PUBLISHED
        self.assertEqual(row["history"], case.name)
        self.assertEqual(row["checked"], ["commandResults", "commandEvents", "singleSocket"])
        plan, replies = case.compile()
        self.assertEqual(replies, ({"ok": 1.0}, {"ok": 1.0}))
        steps = [s for s in plan.steps if s.command or s.request["api"] == model.APPEND]
        self.assertEqual([s.command for s in steps], ["ping", None, "ping"])
        for step in steps[::2]:
            self.assertEqual([c["phase"] for c in step.expect.fields["callbacks"]], ["started", "succeeded"])
            for event in step.expect.fields["callbacks"]:
                key = "mongoc_apm_command_" + event["phase"] + "_get_server_connection_id_int64"
                self.assertEqual(event["calls"][key], case.hello()["connectionId"])
        match(case)
        with self.assertRaises(Violation):
            match(case, driver={"name": "mongoc / framework", "version": "2.6.1 / 2.0"})

    def test_size_includes_ignored_fields_and_bson_overhead(self):
        self.assertNotIn("client", client_frames.greeting(greeting()))
        size = client_frames.greeting(greeting(other=""), metadata=True)["clientBytes"]
        match(model.PUBLISHED, other="x" * (512 - size))
        with self.assertRaises(Violation):
            match(model.PUBLISHED, other="x" * (513 - size))
        with self.assertRaises(Violation):
            client_frames.greeting(legacy({"isMaster": 1, "helloOk": True}), metadata=True)

    def test_whole_tuple_and_position(self):
        alignment = CASES["metadata_version_slot"]
        full = {"name": "mongoc / A / B", "version": "2.6.1 /  / 7"}
        match(alignment, driver=full)
        with self.assertRaises(Violation):
            match(alignment, driver={**full, "version": "2.6.1 / 7"})
        tuples = CASES["metadata_tuple"]
        match(tuples, driver={"name": "mongoc / A / B / A", "version": "2.6.1 / 1 / 2 / 2"})
        with self.assertRaises(Violation):
            match(tuples, driver={**full, "version": "2.6.1 / 1 / 2"})
        reviews = contract.mandatory_reviews([c.compile()[0] for c in model.CASES], contract.rulebook())
        self.assertFalse(reviews)
        for case, version in ((alignment, "2.6.1 / 7"), (tuples, "2.6.1 / 1 / 2")):
            release = CASES[case.name + "_261"]
            self.assertEqual(case.before, release.before)
            match(release, driver={**full, "version": version})
            with self.assertRaises(Violation):
                match(release, driver=full)

    def test_rejections_leave_metadata_intact(self):
        case = CASES["metadata_reject"]
        plan, _ = case.compile()
        self.assertEqual([s.expect.fields["success"] for s in plan.steps if s.request["api"] == model.APPEND],
                         [False] * 4 + [True])
        driver = {"name": "mongoc / framework", "version": "2.6.1 / 2.0"}
        match(case, driver=driver, platform="Framework Platform / runtime")
        with self.assertRaises(Violation):
            match(case, driver=driver, platform="runtime")
        repeated = CASES["metadata_repeat"]
        match(repeated, driver={"name": "mongoc / framework / second", "version": "2.6.1 / 2.0 / 2.0"},
              platform="Framework Platform")
        with self.assertRaises(Violation):
            match(repeated, driver=driver, platform="Framework Platform")

    def test_application_bound_is_in_bytes_and_value_is_permanent(self):
        case = CASES["metadata_utf8"]
        plan, _ = case.compile()
        self.assertEqual([s.expect.fields["success"] for s in plan.steps if s.request["api"] == model.SET_APP],
                         [False, True, False])
        match(case, application={"name": "é" * 64})
        with self.assertRaises(Violation):
            match(case, application={"name": "replaced"})
        late = CASES["metadata_late_name"]
        self.assertEqual([s.expect.fields["success"] for s in late.compile()[0].steps
                          if s.request["api"] == model.SET_APP], [False])
        match(late)
        release = CASES[late.name + "_261"]
        self.assertEqual([s.expect.fields["success"] for s in release.compile()[0].steps
                          if s.request["api"] == model.SET_APP], [True])
        match(release)
        with self.assertRaises(Violation):
            match(late, application={"name": late.late_name})

    def test_metadata_obligations_are_locked_as_peer_only(self):
        rules = contract.rulebook()
        for case in model.CASES:
            plan, replies = case.compile()
            data = contract_export.publish(plan, rules, case, replies)
            self.assertEqual(data["driverPeer"]["handshake"], contract_export.term(case.greeting()))
            with self.assertRaisesRegex(ValueError, "callback lifetime"):
                contract.validate([plan], rules, "client")
