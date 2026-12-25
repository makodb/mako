from copy import deepcopy
import unittest

import contract
import sources
import stream_prose as prose


class ChangeStreamProse(unittest.TestCase):
    def test_removed_numbers_and_topology_exclusions_are_source_checked(self):
        text = "## Prose Tests\n" + "".join(
            f"{n}. " + ("**Removed**" if n in prose.REMOVED else "Example") + "\n"
            + ("cannot be run against sharded topologies\n" if n == 14 else "Body.\n")
            for n in prose.links())
        c = "".join(f'{name}(void)\nTestSuite_AddFull(suite, "/change_stream/{name}", {name}, NULL);\n'
                    for name in sorted(set(prose.FUNCTIONS.values())))
        self.assertEqual(len(prose.extract(text, c)), 19)
        for spec, code in ((text + "20. New\n", c), (text.replace("Removed", "Active", 1), c),
                           (text.replace("cannot", "can"), c), (text, c.replace("prose_test_17", "prose_test_18")),
                           (text, c.replace(", test_change_stream_live_read_prefs,", ", other,"))):
            with self.assertRaises(ValueError):
                prose.extract(spec, code)

    def test_each_active_entry_maps_to_each_applicable_topology(self):
        rows = sources.rows("stream_prose")
        self.assertEqual({row["number"] for row in rows if not row["links"]}, prose.REMOVED)
        self.assertEqual(len({r["cTest"]["registration"] for r in rows if "cTest" in r}), 10)
        self.assertNotIn("cTest", rows[-1])
        self.assertEqual(rows[13]["topologies"], ["replica"])
        self.assertEqual(sum(len(r["topologies"]) for r in rows), 25)
        self.assertEqual([len(contract.compile_plans(name))
                          for name in ("stream-prose", "stream-recovery", "stream-router-faults")], [20, 3, 3])

    def test_citations_and_topologies_cannot_be_substituted(self):
        clients, native, routers = (contract.compile_plans(name)
                                    for name in ("stream-prose", "stream-recovery", "stream-router-faults"))
        rules = contract.rulebook()
        rows = sources.rows("stream_prose")
        changed = deepcopy(rows)
        changed[7]["links"].pop()
        with self.assertRaisesRegex(ValueError, "mapping 8"):
            prose.validate(changed, clients, native, routers, rules)
        with self.assertRaisesRegex(ValueError, "rule site"):
            prose.validate(rows, clients, native, [], rules)
        rules["client.expired_start"]["evidence"] = [prose.PROSE + "#L172-L174"]
        with self.assertRaisesRegex(ValueError, "citation 17"):
            prose.validate(rows, clients, native, routers, rules)
