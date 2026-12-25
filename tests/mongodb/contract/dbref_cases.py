"""Reconcile the ordered DBRef examples and the release's optional libbson key checks."""

import ast
import json
import re

from mongo80 import dbrefs as model
from mongo80.terms import ObjectId, require, same_pattern


def cases(docs):
    def convert(fields):
        if list(fields) == ["$oid"]:
            return ObjectId(bytes.fromhex(fields["$oid"]))
        return fields

    lines = docs[model.SOURCE].splitlines()
    seen = set()
    rows = []
    for name, decode, encode, normalized in (("basic", 163, 229, None), ("extra", 174, 241, None),
                                             ("reorder", 187, 255, 264), ("missing", 198, None, None),
                                             ("type", 208, None, None)):
        for i, doc in enumerate(model.CASES[name]):
            sites = {}
            for key, start in (("decode", decode), ("encode", encode), ("expected", normalized)):
                if start is None:
                    continue
                number = start + i
                seen.add(number)
                # Leading list numbers do not belong to the example.
                example = lines[number - 1].split(chr(96))[1]
                raw = json.loads(example, object_hook=convert)
                expected = model.normalize(doc) if key == "expected" else doc
                require(same_pattern(model.pairs(raw), model.pairs(expected)), f"DBRef example L{number}")
                sites[key] = number
            rows.append({"source": model.SOURCE, "group": name, "history": model.program(name, i + 1, doc).name,
                         "lines": sites})
    actual = {i for i, line in enumerate(lines, 1) if 146 <= i < 270 and re.match(r"\s+\d+\. \x60\{", line)}
    require(seen == actual and len(actual) == 38, "unmapped DBRef example")
    return rows


def validations(root):
    text = (root / model.C_TEST).read_text()
    cases = re.finditer(r"^// Case: dbref/([^\n]+)\n(.*?\n})", text, re.M | re.S)
    rows = []
    for match in cases:
        name, body = match.groups()
        # Only the generated list of literal bytes and the release's explicit assertions are inputs.
        source, = re.findall(r"const uint8_t bytes\[\] = \{(.*?)\};", body, re.S)
        fields = ast.literal_eval("[" + source + "]")
        data = bytes(ord(x) if type(x) is str else x for x in fields)
        require(len(data) == int.from_bytes(data[:4], "little") and data[-1] == 0, "DBRef BSON length")
        flags, = re.findall(r"bson_validate_with_error_and_offset\(&doc, (.*?), &offset, &error\);", body)
        options = {"BSON_VALIDATE_DOLLAR_KEYS": 2, "BSON_VALIDATE_DOLLAR_KEYS | BSON_VALIDATE_DOT_KEYS": 6}
        passed = "ASSERT_OR_PRINT(is_valid, error);" in body
        require(passed != ("mlib_check(!is_valid);" in body), "DBRef verdict")
        code, = re.findall(r"mlib_check\(error.code, eq, (\w+)\);", body)
        message, = re.findall(r'mlib_check\(error.message, str_eq, (".*")\);', body)
        offsets = re.findall(r"mlib_check\(offset, eq, (\d+)\);", body)
        require(len(offsets) == int(not passed), "DBRef validation offset")
        row = {"source": model.C_TEST, "first": text.count("\n", 0, match.start()) + 1,
               "last": text.count("\n", 0, match.end()) + 1, "case": name, "bson": data.hex(),
               "flags": options[flags], "valid": passed, "code": {"0": 0, "BSON_VALIDATE_DOLLAR_KEYS": 2}[code],
               "message": json.loads(message)}
        if offsets:
            row["offset"] = int(offsets[0])
        rows.append(row)
    require(len(rows) == text.count("// Case: dbref/") == 17, "review DBRef validation examples")
    return rows
