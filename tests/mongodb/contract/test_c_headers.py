import unittest

import c_headers
import sources


class PublicHeaders(unittest.TestCase):
    def test_installed_closure_and_separate_platform_include(self):
        headers = {h["installed"]: h for h in sources.rows("client")}
        self.assertEqual(len(headers), 52)
        self.assertEqual(headers["mongoc.h"]["via"], [])
        self.assertEqual(headers["mongoc-version.h"]["header"], "mongoc-version.h.in")
        # Both the APM and client headers include this file. Record the
        # first shortest path and count each declaration once.
        self.assertEqual(headers["mongoc-server-description.h"]["via"],
                         ["mongoc.h", "mongoc-apm.h"])
        self.assertEqual([k for k, h in headers.items() if h["via"] is None],
                         ["mongoc-stream-tls-openssl.h"])
        public = {k for h in headers.values() if h["via"] is not None for k in h["exports"]}
        self.assertEqual(len(public), 769)
        self.assertTrue({"mongoc_server_description_id", "mongoc_server_api_new",
                         "mongoc_read_prefs_new", "mongoc_gridfs_file_set_metadata"} <= public)
        self.assertNotIn("mongoc_stream_tls_openssl_new", public)

    def test_prototypes_and_macro_positions_match_header_ledger(self):
        items = {f["name"]: f for f in sources.rows("functions")}
        expected = {name: (h["header"], line) for h in sources.rows("client")
                    for name, line in h["exports"].items()}
        self.assertEqual(len(items), 770)
        self.assertEqual(expected, {k: (f["header"], f["line"]) for k, f in items.items()})
        self.assertEqual(sum("macroLine" in r for r in items.values()), 10)
        for name in ("md5", "filename", "content_type", "aliases", "metadata"):
            get, put = (items[f"mongoc_gridfs_file_{action}_{name}"] for action in ("get", "set"))
            self.assertEqual(get["line"], put["line"])
            self.assertEqual(get["macroLine"], put["macroLine"])
            self.assertLess(get["macroLine"], get["line"])
            self.assertNotIn("##", get["prototype"])
        self.assertEqual(items["mongoc_server_description_id"]["prototype"],
                         "uint32_t mongoc_server_description_id(const mongoc_server_description_t *description)")
        self.assertEqual(items["mongoc_cursor_get_hint"]["deprecation"],
                         "BSON_DEPRECATED_FOR(mongoc_cursor_get_server_id)")
        self.assertEqual(items["mongoc_stream_tls_openssl_new"]["condition"], "MONGOC_ENABLE_SSL_OPENSSL")

    def test_cycle_safe_closure_and_missing_include(self):
        contents = {"mongoc.h": "#include <mongoc/mongoc-a.h>",
                    "mongoc-a.h": '#include "mongoc-b.h"',
                    "mongoc-b.h": "#include <mongoc/mongoc-a.h>"}
        self.assertEqual(c_headers.reachability(contents)["mongoc-b.h"], ("mongoc.h", "mongoc-a.h"))
        del contents["mongoc-b.h"]
        with self.assertRaisesRegex(ValueError, "missing installed include"):
            c_headers.reachability(contents)

    def test_unclassified_export_or_build_rule_is_an_error(self):
        for text in ("MONGOC_EXPORT(void)\nmongoc_broken",
                     "MONGOC_EXPORT(void)\nmongoc_a(int v) NEW_ATTRIBUTE;",
                     "#ifdef FUTURE\nMONGOC_EXPORT(void)\nmongoc_a(int v);",
                     " BSON_DEPRECATED(x)\n  MONGOC_EXPORT(void)\n  mongoc_a(void);"):
            with self.subTest(text=text), self.assertRaises(ValueError):
                c_headers.declarations(text, "sample.h")
        with self.assertRaises(ValueError):
            c_headers.installed_headers("set (HEADERS\n)\n")
