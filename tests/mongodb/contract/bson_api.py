"""Read public libbson declarations for the BSON corpus witnesses."""

import re


PROSE = {
    "bson-decimal128.h": ("decimal128_from_string", "decimal128_from_string_w_len", "decimal128_to_string"),
    "bson.h": ("append_int32", "append_document_begin", "append_document_end", "append_regex_w_len",
               "append_iter", "append_binary", "validate_with_error", "validate_with_error_and_offset",
               "as_relaxed_extended_json", "as_canonical_extended_json", "init_from_json"),
    "bson-iter.h": ("iter_next", "iter_find", "iter_find_w_len", "iter_find_case", "iter_find_descendant",
                    "iter_binary"),
}


def declarations(root, symbols):
    for header, functions in symbols.items():
        path = "src/libbson/src/bson/" + header
        text = (root / path).read_text()
        for api in functions:
            name = "bson_" + api
            matches = list(re.finditer(r"^BSON_EXPORT\(([^)]+)\)\s+" + name + r"\(([^;]+?)\);", text, re.M))
            if len(matches) != 1:
                raise ValueError("missing or repeated libbson declaration " + name)
            item, = matches
            yield {"name": name, "return": item[1], "arguments": " ".join(item[2].split()),
                   "path": path, "line": text.count("\n", 0, item.start()) + 1}
