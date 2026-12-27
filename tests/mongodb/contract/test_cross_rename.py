import unittest

import contract
from mongo80 import cross_rename as model
from mongo80.terms import Binary, Kind, Long, Ref, Unsupported, Violation, check


def rows(plan, key):
    return [s.expect.fields["cursor"].fields["nextBatch"][0].fields for s in plan.steps if key in s.rules]


def identities(plan):
    return [row.fields["info"].fields["uuid"] for s in plan.steps if s.command == "listCollections"
            and not s.request["nameOnly"] for row in s.expect.fields["cursor"].fields["firstBatch"]]


class CrossRenameTests(unittest.TestCase):
    def test_single_temporary_namespace_and_new_identity(self):
        plan = model.history("replace", True)
        source, target, new_id = identities(plan)[1:]
        self.assertEqual(len({source.name, target.name, new_id.name}), 3)
        self.assertTrue(new_id.fresh)
        drop, = rows(plan, "cross.dropped")
        self.assertEqual(drop["collectionUUID"], Ref(source.name))
        create, first, second = rows(plan, "cross.build")
        self.assertEqual([row["operationType"] for row in (create, first, second)],
                         ["create", "createIndexes", "createIndexes"])
        temp = create["ns"].fields["coll"]
        self.assertEqual(temp.kind, Kind.RENAME_TEMP)
        env = {}
        check(temp, "tmpa0Bb9.renameCollection", env)
        for wrong in ("tmpXXXX.renameCollection", "tmp_aLLL.renameCollection", "tmpABC09.renameCollection\n",
                      "tmpé1234.renameCollection", "tmpabcde.foo", "moved", None):
            with self.assertRaises(Violation):
                check(temp, wrong, {})
        copied = rows(plan, "cross.insert")
        self.assertEqual([r["fullDocument"] for r in copied], list(model.DOCS))
        for row in (first, second, *copied):
            self.assertEqual(row["collectionUUID"], Ref(new_id.name))
        rename, = rows(plan, "cross.renamed")
        for row in (first, second, *copied, rename):
            with self.assertRaises(Violation):
                check(row["ns"].fields["coll"], "tmpabcde.renameCollection", env)
        old, new = Binary(b"A" * 16, 4), Binary(b"B" * 16, 4)
        desc = rename["operationDescription"]
        env[target.name] = old
        check(desc, {"to": rename["to"], "dropTarget": old}, env)
        for wrong in (new, True, None):
            with self.assertRaises(Violation):
                check(desc, {"to": rename["to"], "dropTarget": wrong}, env)

    def test_target_collection_skips_the_temporary_namespace(self):
        self.assertEqual(len(contract.compile_plans("cross-rename")), 6)
        for mode in ("fresh", "replace"):
            plan = model.history(mode, False)
            self.assertFalse(rows(plan, "cross.build"))
            self.assertFalse(rows(plan, "cross.insert"))
            notices = [s for s in plan.steps if s.pending]
            self.assertEqual([s.expect.fields["cursor"].fields["nextBatch"][0].fields["operationType"]
                              for s in notices], ["drop", "rename", "invalidate", "invalidate"])
            for step in notices[-2:]:
                self.assertEqual(step.expect.fields["cursor"].fields["id"], Long(0))
            if mode == "fresh":
                rename, = rows(plan, "cross.renamed")
                with self.assertRaises(Violation):
                    check(rename["operationDescription"], {"to": rename["to"], "dropTarget": True}, {})

    def test_rejection_preserves_both_sides_and_both_streams(self):
        for database in (True, False):
            plan = model.history("reject", database)
            command, = [s for s in plan.steps if "cross.copy" in s.rules]
            self.assertFalse(command.request["dropTarget"])
            with self.assertRaises(Violation):
                check(command.expect, {"ok": 1}, {})
            _, src, dst, after_src, after_dst = identities(plan)
            self.assertEqual([after_src, after_dst], [Ref(src.name), Ref(dst.name)])
            self.assertEqual([e["collectionUUID"] for e in rows(plan, "cross.marker")], [after_src, after_dst])
            self.assertFalse(rows(plan, "stream.invalidate"))
            self.assertEqual(len([s for s in plan.steps if s.command == "killCursors"]), 2)
        with self.assertRaises(Unsupported):
            model.history("other", True)
