"""Pinned libmongoc header grammar. Reject unclassified export declarations."""

from pathlib import Path
import re

PUBLIC = Path("src/libmongoc")
PREFIX = PUBLIC / "src/mongoc"
# Header-only declarations in both pinned shared builds. Check these at
# build time, separately from the public signature and call inventories.
DECLARATION_ONLY = {f"mongoc_cursor_{op}_hint": f"mongoc_cursor_{op}_server_id" for op in ("get", "set")}


def verify_symbols(declarations, missing):
    if set(missing) != DECLARATION_ONLY.keys() or len(missing) != len(DECLARATION_ONLY):
        raise ValueError(f"libmongoc symbol availability changed: {sorted(missing)}")
    for name, replacement in DECLARATION_ONLY.items():
        if (replacement not in declarations
                or declarations[name].get("deprecation") != f"BSON_DEPRECATED_FOR({replacement})"):
            raise ValueError(f"unexpected replacement for {name}")


DECLARATION = re.compile(
    r"^MONGOC_EXPORT\(([^()\n]+)\)\s+(mongoc_\w+)\s*\(([^();]*)\)\s*([^;]*);", re.M)
INCLUDE = re.compile(r'^\s*#\s*include\s*[<"](?:mongoc/)?(mongoc[\w-]*\.h)[>"]', re.M)
ACCESSOR = re.compile(r"^(MONGOC_GRIDFS_FILE_(?:STR|BSON)_HEADER)\((\w+)\)$", re.M)
INSTALL = re.compile(r"^set \(HEADERS\n(.*?)^\)", re.M | re.S)
DEPRECATED = re.compile(r"^(BSON_DEPRECATED(?:_FOR)?\([^\n]*\))\s*$", re.M)


def line(text, pos):
    return text.count("\n", 0, pos) + 1


def installed_headers(cmake):
    match = INSTALL.search(cmake)
    if not match or not re.search(r"install\s*\(\s*FILES \$\{HEADERS\}\s+DESTINATION "
                                  r'"\$\{MONGOC_INSTALL_INCLUDEDIR\}/mongoc"\s*\)', cmake):
        raise ValueError("missing libmongoc header installation rule")
    result = {}
    for offset, path in enumerate(match[1].splitlines(), line(cmake, match.start(1))):
        item = re.fullmatch(r"\s*\$\{PROJECT_(BINARY|SOURCE)_DIR\}/src/mongoc/([\w-]+\.h)\s*", path)
        if not item:
            raise ValueError(f"unclassified public header at line {offset}")
        # CMake repeats the bulk-write header in this release.
        result.setdefault(item[2], (offset, item[1] == "BINARY"))
    return result


def reachability(headers):
    queue = [("mongoc.h", ())]
    paths = {}
    while queue:
        name, via = queue.pop(0)
        if name in paths:
            continue
        if name not in headers:
            raise ValueError(f"missing installed include {name}")
        paths[name] = via
        for child in INCLUDE.findall(headers[name]):
            queue.append((child, (*via, name)))
    return paths


def normalized(text):
    return " ".join(text.split())


def entries(text):
    """Collect ordinary declarations and expand the two public GridFS macros."""
    ordinary = list(DECLARATION.finditer(text))
    if len(ordinary) != len(re.findall(r"^MONGOC_EXPORT\b", text, re.M)):
        raise ValueError("unparsed public C declaration")
    for found in ordinary:
        yield found, line(text, found.start(2)), None
    templates = {}
    for macro in re.finditer(r"^#define (MONGOC_GRIDFS_FILE_\w+_HEADER)\(name\)\s*\\\n"
                             r"((?:[^\n]*\\\n)*[^\n]+)", text, re.M):
        body = "\n".join(part.strip() for part in macro[2].split("\\\n"))
        templates[macro[1]] = (body, line(text, macro.start()))
    if len(re.findall(r"^[ \t]+MONGOC_EXPORT\b", text, re.M)) != 2 * len(templates):
        raise ValueError("unclassified nested C export")
    for call in ACCESSOR.finditer(text):
        body, definition = templates[call[1]]
        declarations = list(DECLARATION.finditer(body.replace("##name", call[2])))
        if len(declarations) != 2 or any(not m[2].endswith("_" + call[2]) for m in declarations):
            raise ValueError("invalid GridFS accessor macro")
        for found in declarations:
            yield found, line(text, call.start()), definition


def declarations(text, name):
    deprecations = {line(text, m.start()): m[1] for m in DEPRECATED.finditer(text)}
    records = []
    for item, location, definition in entries(text):
        start = line(text, item.start()) if definition is None else location
        before = text.splitlines()[:start - 1]
        guards = []
        for s in before:
            if re.match(r"^#if", s):
                guards.append(s)
            elif s.startswith("#endif"):
                guards.pop()
        conditions = [g for g in guards if not g.startswith("#ifndef MONGOC_") or not g.endswith("_H")]
        if any(g not in ("#ifdef MONGOC_ENABLE_SSL", "#ifdef MONGOC_ENABLE_SSL_OPENSSL") for g in conditions):
            raise ValueError(f"unclassified declaration condition for {item[2]}")
        suffix = normalized(item[4])
        if suffix and not re.fullmatch(r"BSON_GNUC_(?:WARN_UNUSED_RESULT|PURE|PRINTF\s*\(\d+,\s*\d+\))", suffix):
            raise ValueError(f"unclassified annotation for {item[2]} {suffix}")
        signature = normalized(item[1]) + " " + item[2] + "(" + normalized(item[3]) + ")"
        record = {"name": item[2], "header": name, "line": location, "prototype": signature}
        if definition:
            record["macroLine"] = definition
        if conditions:
            record["condition"] = conditions[-1].split()[-1]
        if start - 1 in deprecations:
            record["deprecation"] = deprecations.pop(start - 1)
        if suffix:
            record["annotation"] = suffix
        records.append(record)
    if deprecations:
        raise ValueError(f"unattached deprecation in {name} at {list(deprecations)}")
    return sorted(records, key=lambda r: (r["line"], r["name"]))


def inventory(root):
    installs = installed_headers((root / PUBLIC / "CMakeLists.txt").read_text())
    source = {name: name + ".in" if generated else name for name, (_, generated) in installs.items()}
    headers = {name: (root / PREFIX / path).read_text() for name, path in source.items()}
    paths = reachability(headers)
    client = []
    functions = {}
    for name in sorted(headers):
        exports = {}
        for record in declarations(headers[name], source[name]):
            key = record["name"]
            if key in functions:
                raise ValueError(f"ambiguous C declaration {key}")
            functions[key] = record
            exports[key] = record["line"]
            doc = PUBLIC / "doc" / (key + ".rst")
            if (root / doc).is_file():
                record["document"] = doc.as_posix()
        client.append({"header": source[name], "installed": name, "cmakeLine": installs[name][0],
                       "via": paths.get(name), "exports": exports})
    return client, list(functions.values())
