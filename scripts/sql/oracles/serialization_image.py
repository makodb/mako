#!/usr/bin/env python3
"""Read an exported image with pinned SQLite and its test reverse collation."""

import ctypes as c
from pathlib import Path
import sys
import tomllib


def main():
    library, path, sql = sys.argv[1:]
    lib = c.CDLL(library)
    pointer = c.c_void_p
    compare = c.CFUNCTYPE(c.c_int, pointer, c.c_int, pointer, c.c_int, pointer)
    result = c.CFUNCTYPE(c.c_int, pointer, c.c_int,
                        c.POINTER(c.c_char_p), c.POINTER(c.c_char_p))
    for name, args, returns in [
        ("sqlite3_sourceid", [], c.c_char_p),
        ("sqlite3_open_v2", [c.c_char_p, c.POINTER(pointer), c.c_int, pointer], c.c_int),
        ("sqlite3_close", [pointer], c.c_int),
        ("sqlite3_errmsg", [pointer], c.c_char_p),
        ("sqlite3_create_collation_v2", [pointer, c.c_char_p, c.c_int, pointer,
                                         compare, pointer], c.c_int),
        ("sqlite3_exec", [pointer, c.c_char_p, result, pointer, pointer], c.c_int),
    ]:
        function = getattr(lib, name)
        function.argtypes, function.restype = args, returns
    root = Path(__file__).resolve().parents[3]
    pin = tomllib.loads((root / "dependencies/sqlite-oracle/pin.toml").read_text())
    assert lib.sqlite3_sourceid().decode() == pin["source_id"]
    db = pointer()
    assert lib.sqlite3_open_v2(str(path).encode(), c.byref(db), 1, None) == 0

    @compare
    def reverse(_, left_size, left, right_size, right):
        left, right = c.string_at(left, left_size), c.string_at(right, right_size)
        return (right > left) - (right < left)

    rows = []

    @result
    def row(_, count, values, names):
        rows.append("|".join(values[i].decode() if values[i] is not None else ""
                             for i in range(count)))
        return 0

    try:
        assert lib.sqlite3_create_collation_v2(db, b"reverse", 1, None, reverse, None) == 0
        status = lib.sqlite3_exec(db, sql.encode(), row, None, None)
        assert status == 0, (status, lib.sqlite3_errmsg(db).decode())
        print("\n".join(rows))
    finally:
        assert lib.sqlite3_close(db) == 0


if __name__ == "__main__":
    main()
