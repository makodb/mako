from copy import deepcopy
from dataclasses import replace
import unittest

import contract
import enumeration_target
from mongo80 import enumerate_collections as model, replica
from mongo80.terms import Binary, Long, Violation, check


class CollectionEnumeration(unittest.TestCase):
    def test_four_profiles_and_four_reviewed_inputs(self):
        cases = model.histories()
        self.assertEqual((len(cases), len({p.name for p in cases})), (16, 16))
        for p in cases:
            step, = p.steps
            req = step.request
            self.assertEqual([s["options"].get("capped", False) for s in req["seed"]], [False, True])
            self.assertTrue(all(s["document"] and s["index"] for s in req["seed"]))
            uri = enumeration_target.uri(27118, p, None)
            if p.profile == replica.VOTERS:
                self.assertIn("readPreference=secondary", uri)
                self.assertEqual("replicaSet=" in uri, req["observeCatalogMember"] == "primary")
            bad = replace(step, request={**req, "database": "unreviewed"})
            with self.assertRaisesRegex(ValueError, "reviewed"):
                enumeration_target.uri(27118, replace(p, steps=(bad,)), None)
        self.assertEqual(sum(hasattr(p.steps[0], "review") for p in cases), 8)

    @staticmethod
    def event(db, cmd, port=27118):
        return {"database": db, "name": next(iter(cmd)), "command": cmd, "host": f"localhost:{port}", "server": 1}

    def test_capped_filter_and_explicit_false(self):
        for case in ("capped", "full_filter"):
            step, = model.program("primary", case).steps
            cmd = {"listCollections": 1, "filter": {"options.capped": True}, "nameOnly": case == "capped"}
            event = self.event(step.request["database"], cmd)
            actual = enumeration_target.project({"events": [event], "success": True, "names": ["limited"]}, 27118)
            check(step.expect, actual, {})
            for names in ([], ["ordinary"], ["limited"] * 2, ["limited", "indexes$1"]):
                with self.assertRaises(Violation):
                    check(step.expect, {**actual, "names": names}, {})
            if case == "capped":
                check(step.review.expect, {**actual, "names": []}, {})
                with self.assertRaises(Violation):
                    check(step.review.expect, actual, {})

    def test_cursor_comment_is_separate_from_readback_and_route(self):
        step, = model.program("secondary", "pages").steps
        req = step.request
        first = self.event(req["database"], {"listCollections": 1, **req["opts"]})
        more = self.event(req["database"], {"getMore": Long(3), "collection": "$cmd.listCollections"})
        rows = [{"name": item["name"], "type": "collection", "info": {"uuid": Binary(bytes([i]) * 16, 4)},
                 "options": item["options"], "idIndex": {"v": 2, "key": {"_id": 1}, "name": "_id_"}}
                for i, item in enumerate(req["seed"])]

        def observation():
            return enumeration_target.project({"success": True, "events": deepcopy([first, more]), "rows": rows}, 27118)

        check(step.expect, observation(), {})
        with self.assertRaises(Violation):
            check(step.review.expect, observation(), {})
        more["command"]["comment"] = model.COMMENT
        check(step.review.expect, observation(), {})
        with self.assertRaises(Violation):
            check(step.expect, observation(), {})
        more["host"] = "localhost:27119"
        wrong = observation()
        self.assertFalse(wrong["route"])
        self.assertFalse(wrong["sameServer"])
        with self.assertRaises(Violation):
            check(step.review.expect, wrong, {})
        more["host"] = first["host"]
        rows[0]["idIndex"]["ns"] = "db.coll"
        with self.assertRaises(Violation):
            check(step.review.expect, observation(), {})

    def test_all_observers_are_registered(self):
        rules = contract.rulebook()
        self.assertTrue(contract.public_programs(rules, "driver-helpers", contract.helper_programs()))
