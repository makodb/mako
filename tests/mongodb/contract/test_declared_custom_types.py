"""Auditable evidence and boundary tests for named custom BSON serializers."""

import unittest

import sources
from mongo80 import idl_inputs as inputs
from mongo80.terms import Binary, Code, Long, Timestamp, Undefined


class DeclaredCustomTypes(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.types = {r["symbol"]: r for r in sources.rows("declarations") if "command" not in r}

    def form(self, name, value):
        return inputs.domain({"type": name}, value, self.types, {})

    def test_citations_start_at_the_matching_any_serializer(self):
        self.assertEqual(len(inputs.PARSERS), 23)
        for name, shape in inputs.PARSERS.items():
            decl = self.types[name]
            with self.subTest(name=name):
                self.assertEqual(decl["bson"], ["any"])
                self.assertTrue(shape.evidence[0].startswith(f"{decl['source']}#L{decl['line']}-L"))
                self.assertTrue(set(shape.checked).isdisjoint(shape.outside))
                self.assertEqual(len(set(shape.evidence)), len(shape.evidence))
                expected = inputs.Form.CHECKED if name in ("IDLAnyType", "Comment") else inputs.Form.CUSTOM
                if name == "optionalBool":
                    expected = inputs.Form.OUTSIDE
                self.assertIs(self.form(name, Undefined()), expected)

    def test_outer_shapes_do_not_license_unknown_representations(self):
        cases = {
            "optionalBool": ([True, False], ["invalid", None, {}, [], Undefined()]),
            "indexHint": (["_id_", {"_id": 1}], []),
            "aggregateCursor": ([{"batchSize": 0}], []),
            "explainVerbosity": ([False, True], []),
            "pipeline": ([[], [{"$count": "n"}]], [[1]]),
            "update_modification": ([{"$set": {"a": 1}}, [{"$unset": "a"}]], [["not a stage"]]),
            "countLimit": ([-3, 0], []),
            "multi_delete_bool": ([0, 1, Long(1)], [-1, 2, 0.5]),
            "boolNoOpSerializer": ([False], []),
            "IndexHintSpecs": ([{}, [{}]], [[None]]),
            "ReadConcernLogicalTime": ([Timestamp(9)], []),
            "optime": ([{"ts": Timestamp(8), "t": Long(1)}], []),
            "UserName": ([{"user": "test", "db": "test"}], [1]),
            "RoleName": ([{"role": "read", "db": "test"}], [1, {}]),
            "RoleNameOrString": (["read", {"role": "read", "db": "test"}], [1, {"role": "read"}]),
            "mapReduceJavascriptCodeType": (["function(){}", Code("function(){}")], [True]),
            "mapReduceJavascriptCodeNullPermittedType": ([None, "function(){}", Code("function(){}")], [False]),
            "mapReduceOutOptionsType": (["results", {"inline": 1}], []),
            "mapReduceGlobalVariableScopeType": ([{"x": 3}], []),
            "ObjectOrUnset": (["unset", {}], [None]),
            "ParsedPrivilegeFormat": (["asUserFragment", True], []),
        }
        self.assertEqual(cases.keys(), inputs.PARSERS.keys() - {"IDLAnyType", "Comment"})
        for name, (inside, outside) in cases.items():
            with self.subTest(name=name):
                for example in inside:
                    self.assertIs(self.form(name, example), inputs.Form.CHECKED)
                if name != "UserName":
                    outside.append(Binary(b"wrong"))
                for example in outside:
                    self.assertIs(self.form(name, example), inputs.Form.OUTSIDE)
        for name, value in (("ParsedPrivilegeFormat", "not-a-mode"), ("ObjectOrUnset", "reset"),
                            ("multi_delete_bool", False), ("indexHint", None)):
            self.assertIs(self.form(name, value), inputs.Form.CUSTOM)
