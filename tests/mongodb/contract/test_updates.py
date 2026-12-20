import unittest

import contract
from mongo80.model import Model
from mongo80.terms import Unsupported, Violation, check


class UpdateTests(unittest.TestCase):
    def test_positional_selection_and_count(self):
        m = Model("positional", "c")
        m.issue({"insert": "c", "documents": [{"_id": 1, "x": [2, 3, 2, 3]}]})
        m.issue({"update": "c", "updates": [{"q": {"x": 2}, "u": {"$set": {"x.$": 8}}}]})
        self.assertEqual(m.state.data[1]["x"], [8, 3, 2, 3])
        m.issue({"update": "c", "updates": [
            {"q": {}, "u": {"$inc": {"x.$[n]": 1}}, "arrayFilters": [{"n": {"$gte": 3}}]}]})
        self.assertEqual(m.state.data[1]["x"], [9, 4, 2, 4])
        check(m.steps[-1].expect, {"ok": 1, "n": 1, "nModified": 1}, {})
        with self.assertRaises(Violation):
            check(m.steps[-1].expect, {"ok": 1, "n": 1, "nModified": 3}, {})

    def test_push_order(self):
        m = Model("ordering", "c")
        m.issue({"insert": "c", "documents": [{"_id": 1, "v": [5, 3, 2]}]})
        push = {"$slice": 3, "$sort": 1, "$position": 1, "$each": [6, 1]}
        m.issue({"update": "c", "updates": [{"q": {}, "u": {"$push": {"v": push}}}]})
        self.assertEqual(m.state.data[1]["v"], [1, 2, 3])

    def test_sorted_single_and_images(self):
        m = Model("image", "c")
        m.issue({"insert": "c", "documents": [{"_id": 1, "v": 7}, {"_id": 2, "v": 7}]})
        m.issue({"findAndModify": "c", "sort": {"v": 1, "_id": -1}, "fields": {"v": 1},
                 "update": {"$inc": {"v": 1}}})
        reply = {"ok": 1, "value": {"_id": 2, "v": 7},
                 "lastErrorObject": {"n": 1, "updatedExisting": True}}
        check(m.steps[-1].expect, reply, {})
        with self.assertRaises(Violation):
            check(m.steps[-1].expect, {**reply, "value": {"_id": 2, "v": 8}}, {})
        self.assertEqual(m.state.data, {1: {"_id": 1, "v": 7}, 2: {"_id": 2, "v": 8}})
        with self.assertRaises(Unsupported):
            m.issue({"update": "c", "updates": [
                {"q": {}, "multi": True, "sort": {"_id": 1}, "u": {"$inc": {"v": 2}}}]})

    def test_upsert_identity_and_count(self):
        m = Model("upsert", "c")
        for index in range(2):
            m.issue({"update": "c", "updates": [
                {"q": {"_id": 3}, "upsert": True, "u": {"$setOnInsert": {"x": index}}}]})
            reply = {"ok": 1.0, "n": 1, "nModified": 0}
            if index == 0:
                reply["upserted"] = [{"index": 0, "_id": 3}]
            check(m.steps[-1].expect, reply, {})
            with self.assertRaises(Violation):
                check(m.steps[-1].expect, {**reply, "nModified": 1}, {})
        self.assertEqual(m.state.data[3], {"_id": 3, "x": 0})

    def test_conflicting_or_ambiguous_modifiers_do_not_publish(self):
        m = Model("invalid", "c")
        m.issue({"insert": "c", "documents": [{"_id": 1, "x": 7}]})
        for update in ({"$set": {"_id": 8}}, {"$inc": {"x": 1}, "$unset": {"x": ""}},
                       {"$rename": {"x": "x"}}, {"_id": 2}):
            with self.assertRaises(Unsupported):
                m.issue({"update": "c", "updates": [{"q": {"_id": 1}, "u": update}]})
        self.assertEqual(m.state.data[1], {"_id": 1, "x": 7})
