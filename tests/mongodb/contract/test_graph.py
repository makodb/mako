import unittest

import contract
from mongo80 import graph_cases as cases
from mongo80.aggregation import pipeline
from mongo80.expressions import ExpressionFailure
from mongo80.terms import Bag, Long, Unsupported, Violation, check


def traverse(rows=None, **opts):
    return pipeline(cases.starts() if rows is None else rows, cases.travel(**opts), set(),
                    sources={"stock": cases.nodes()})


class GraphTests(unittest.TestCase):
    def test_cycle_and_multi_root_searches_visit_once(self):
        # The airport example includes two back edges to the root.
        original = cases.starts()
        rows = traverse(original, depthField="level", maxDepth=2)
        self.assertEqual(cases.starts(), original)
        self.assertEqual(rows[1]["hits"], Bag([]))
        self.assertEqual(rows[2]["hits"], rows[3]["hits"])
        docs = [{**d, "level": Long(depth)} for d, depth in zip(cases.nodes(), [0, 1, 1, 2])]
        expect = rows[0]["hits"]
        check(expect, docs[::-1], {})
        for bad in (docs[:-1], docs + docs[:1], [{**docs[0], "level": 0}, *docs[1:]],
                    [{**docs[0], "level": Long(2)}, *docs[1:]]):
            with self.assertRaises(Violation):
                check(expect, bad, {})

    def test_recursive_gate_stops_the_branch(self):
        only = traverse(restrictSearchWithMatch={"open": True})[0]["hits"]
        check(only, [cases.nodes()[i] for i in (0, 2)], {})
        literal = traverse(restrictSearchWithMatch={"name": "$name"})[0]["hits"]
        check(literal, cases.nodes()[:1], {})
        check(traverse(maxDepth=0)[0]["hits"], cases.nodes()[:1], {})
        check(traverse()[0]["hits"], cases.nodes(), {})

    def test_unrecognized_source_and_invalid_depth(self):
        for n in (-1, 1.25):
            with self.assertRaisesRegex(ExpressionFailure, "graph.invalid_depth"):
                traverse(maxDepth=n)
        with self.assertRaises(Unsupported):
            pipeline(cases.starts(), cases.travel(), set(), sources={})
        with self.assertRaises(Unsupported):
            traverse([{"_id": 1, "at": [["nested"]]}])
        with self.assertRaises(Unsupported):
            traverse(depthField="node")
