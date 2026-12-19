#!/usr/bin/env python3
"""Compare sleep, reallocation and private database images through public C APIs."""

import argparse
import ctypes
import hashlib
import json
from pathlib import Path
import re
import resource
import subprocess
import time
import tomllib

ROOT = Path(__file__).resolve().parents[2]
MEMORY_CASES = [
    "null-zero-and-negative", "grow-across-apis", "shrink-across-apis",
    "same-size", "rejected-size-keeps-allocation", "unsigned-zero-frees",
    "signed-nonpositive-frees", "malloc-realloc-free-interoperability",
    "unsigned-null-allocates",
]
SLEEP_CASES = [
    {"requested": n, "returned": max(n, 0), "minimum_wait": 1}
    for n in [-2147483648, -50, -1, 0, 1, 2, 10]
]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sqlite-directory", type=Path, required=True)
    parser.add_argument("--reference-library", type=Path)
    parser.add_argument("--frontend", type=Path, required=True)
    parser.add_argument("--library", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--cc", default="cc")
    parser.add_argument("--cxx", default="c++")
    args = parser.parse_args()
    if not (Path("/.dockerenv").exists() or Path("/run/.containerenv").exists()):
        parser.error("run this native C check inside the build container")
    sqlite = args.sqlite_directory.resolve()
    frontend = args.frontend.resolve()
    libraries = {
        "sqlite": (args.reference_library or sqlite / "libsqlite3.so").resolve(strict=True),
        "frontend": args.library.resolve(strict=True),
    }
    pin_path = ROOT / "dependencies/sqlite-oracle/pin.toml"
    pin = tomllib.loads(pin_path.read_text())
    source = sqlite / "sqlite3.c"
    if hashlib.sha3_256(source.read_bytes()).hexdigest() != pin["source_sha3_256"]:
        parser.error("reference source differs from the pinned SQLite release")
    header_text = (sqlite / "sqlite3.h").read_text()
    for macro, expected in [("SQLITE_VERSION", pin["version"]), ("SQLITE_SOURCE_ID", pin["source_id"])]:
        declaration = re.search(r'^#define\s+' + macro + r'\s+"([^"]+)"', header_text, re.M)
        if not declaration or declaration.group(1) != expected:
            parser.error(f"reference header differs from pinned {macro}")
    reference = ctypes.CDLL(str(libraries["sqlite"]))
    for name, expected in [("sqlite3_libversion", pin["version"]), ("sqlite3_sourceid", pin["source_id"])]:
        function = getattr(reference, name)
        function.restype = ctypes.c_char_p
        function.argtypes = []
        if function().decode("ascii") != expected:
            parser.error(f"reference library differs from pinned {name}")
    headers = {"sqlite": sqlite, "frontend": frontend / "bindings/c/include"}
    fixtures = {
        "memory": frontend / "bindings/c/tests/sqlite3_memory_tests.c",
        "sleep": ROOT / "sql/mako-sql-capi/tests/c_sleep.c",
        "image": ROOT / "sql/mako-sql-capi/tests/c_deserialize.c",
    }
    paths = [pin_path, source, sqlite / "sqlite3", Path(__file__), *libraries.values(), *fixtures.values()]
    paths.extend(header / "sqlite3.h" for header in headers.values())
    inputs = {str(path): sha(path) for path in paths}
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    results = []
    error = None

    def run(label, command, timeout=120):
        log = output / (label + ".log")
        started = time.monotonic()
        with log.open("x") as stream:
            result = subprocess.run(command, stdout=stream, stderr=subprocess.STDOUT,
                                    timeout=timeout, preexec_fn=disable_core)
        results.append({"label": label, "command": command,
                        "returncode": result.returncode,
                        "seconds": time.monotonic() - started,
                        "log": str(log), "log_sha256": sha(log)})
        result.check_returncode()
        return log.read_text()

    try:
        # Type-check declarations independently from the dynamically loaded
        # memory test, which otherwise cannot detect header ABI mistakes.
        abi = output / "declarations.c"
        abi.write_text("""#include <sqlite3.h>

int (*sleep_ms)(int) = sqlite3_sleep;
void *(*resize)(void *, int) = sqlite3_realloc;
void *(*resize64)(void *, sqlite3_uint64) = sqlite3_realloc64;

typedef void (*step_callback)(sqlite3_context *, int, sqlite3_value **);
typedef void (*final_callback)(sqlite3_context *);
typedef void (*destructor)(void *);

int (*check_bind)(sqlite3_stmt *, int, const char *, int, destructor) = sqlite3_bind_text;
int (*check_window)(sqlite3 *, const char *, int, int, void *, step_callback,
                    final_callback, final_callback, step_callback, destructor) =
    sqlite3_create_window_function;
sqlite3 *(*check_context)(sqlite3_context *) = sqlite3_context_db_handle;
sqlite3_value *(*check_column)(sqlite3_stmt *, int) = sqlite3_column_value;
sqlite3_value *(*check_dup)(const sqlite3_value *) = sqlite3_value_dup;
void (*check_result)(sqlite3_context *, const void *, int, destructor) = sqlite3_result_blob;
long long (*check_rowid)(sqlite3 *) = sqlite3_last_insert_rowid;
void (*check_set_rowid)(sqlite3 *, long long) = sqlite3_set_last_insert_rowid;
unsigned char *(*check_serialize)(sqlite3 *, const char *, long long *, unsigned int) =
    sqlite3_serialize;
void *(*check_malloc)(unsigned long long) = sqlite3_malloc64;
int (*count_words)(void) = sqlite3_keyword_count;
int (*name_word)(int,const char **,int *) = sqlite3_keyword_name;
int (*check_word)(const char *,int) = sqlite3_keyword_check;
int (*match_glob)(const char *,const char *) = sqlite3_strglob;
int (*match_like)(const char *,const char *,unsigned int) = sqlite3_strlike;
void *(*client_get)(sqlite3 *, const char *) = sqlite3_get_clientdata;
int (*client_set)(sqlite3 *, const char *, void *, destructor) = sqlite3_set_clientdata;
const void *(*message16)(sqlite3 *) = sqlite3_errmsg16;
void (*error16)(sqlite3_context *, const void *, int) = sqlite3_result_error16;
int (*stmt_explain)(sqlite3_stmt *, int) = sqlite3_stmt_explain;
int (*error_offset)(sqlite3 *) = sqlite3_error_offset;
int (*legacy8)(sqlite3 *, const char *, int, sqlite3_stmt **, const char **) = sqlite3_prepare;
int (*legacy16)(sqlite3 *, const void *, int, sqlite3_stmt **, const void **) = sqlite3_prepare16;
int (*expired)(sqlite3_stmt *) = sqlite3_expired;
int (*aggregate_count)(sqlite3_context *) = sqlite3_aggregate_count;
sqlite3_str *(*new_str)(sqlite3 *) = sqlite3_str_new;
char *(*finish_str)(sqlite3_str *) = sqlite3_str_finish;
int (*length_str)(sqlite3_str *) = sqlite3_str_length;
int (*error_str)(sqlite3_str *) = sqlite3_str_errcode;
char *(*value_str)(sqlite3_str *) = sqlite3_str_value;
void (*reset_str)(sqlite3_str *) = sqlite3_str_reset;
void (*append_str)(sqlite3_str *, const char *, int) = sqlite3_str_append;
void (*append_all)(sqlite3_str *, const char *) = sqlite3_str_appendall;
void (*append_char)(sqlite3_str *, int, char) = sqlite3_str_appendchar;
void (*append_fmt)(sqlite3_str *, const char *, ...) = sqlite3_str_appendf;
void (*append_args)(sqlite3_str *, const char *, va_list) = sqlite3_str_vappendf;
char *(*render_args)(const char *, va_list) = sqlite3_vmprintf;
char *(*render_fixed)(int, char *, const char *, va_list) = sqlite3_vsnprintf;
""")
        image = output / "source.db"
        run("create-image", [str(sqlite / "sqlite3"), str(image),
            "CREATE TABLE t(x); INSERT INTO t VALUES(7); CREATE INDEX by_x ON t(x)"])
        inputs[str(image)] = sha(image)
        for header_name, header in headers.items():
            for language, compiler, standard in [("c", args.cc, "c11"), ("c++", args.cxx, "c++17")]:
                run(header_name + "-" + language + "-abi", [compiler, "-std=" + standard,
                    "-Wall", "-Wextra", "-Werror", "-x", language,
                    "-I" + str(header), "-fsyntax-only", str(abi)])
                run(header_name + "-" + language + "-image-abi", [compiler, "-std=" + standard,
                    "-Wall", "-Wextra", "-Werror", "-x", language,
                    "-I" + str(header), "-fsyntax-only", str(fixtures["image"])])
        for library_name, library in libraries.items():
            for header_name, header in headers.items():
                for fixture_name, fixture in fixtures.items():
                    label = library_name + "-" + header_name + "-" + fixture_name
                    binary = output / label
                    # Load the native library at process startup. Its Masstree
                    # dependency needs static TLS before dlopen is called.
                    run(label + "-build", [args.cc, "-std=c11", "-Wall", "-Wextra", "-Werror",
                        "-I" + str(header), str(fixture), "-Wl,--no-as-needed", str(library),
                        "-Wl,--as-needed", "-Wl,-rpath," + str(library.parent), "-ldl",
                        "-o", str(binary)])
                    command = [str(binary)]
                    if fixture_name == "memory":
                        command.append(str(library))
                    elif fixture_name == "image":
                        command.append(str(image))
                    text = run(label, command, timeout=30)
                    if fixture_name == "memory":
                        actual = text.splitlines()
                        expected = ["PASS " + name for name in MEMORY_CASES]
                    elif fixture_name == "image":
                        actual = text.splitlines()
                        expected = ["PASS image-round-trip"]
                    else:
                        actual = [{k: v for k, v in json.loads(line).items() if k != "elapsed_ns"}
                                  for line in text.splitlines()]
                        expected = SLEEP_CASES
                    if actual != expected:
                        raise ValueError(f"{label}: expected {expected!r}, got {actual!r}")
                    results[-1].update(observations=len(actual), binary=str(binary), binary_sha256=sha(binary))
        for path, digest in inputs.items():
            if sha(path) != digest:
                raise ValueError(f"input changed during qualification: {path}")
    except Exception as exc:
        error = repr(exc)
    report = {"inputs_sha256": inputs, "results": results, "error": error,
              "unique_scenarios": {"memory": len(MEMORY_CASES), "sleep": len(SLEEP_CASES), "image": 1},
              "scope": "Nine allocation cases, seven sleep cases and a private image round trip against pinned SQLite and the supplied frontend, each compiled with both headers. C/C++ declaration checks. No persistent catalog, global allocator configuration or full SQLite compatibility qualification."}
    (output / "result.json").write_text(json.dumps(report, indent=2) + "\n")
    if error:
        raise SystemExit(error)
    print("C utilities: 9 allocation cases, 7 sleep cases and a database image round trip match SQLite with both headers")


def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def disable_core():
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))


if __name__ == "__main__":
    main()
