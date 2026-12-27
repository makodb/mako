"""Reproduce the interface inventory from immutable documentation and C sources."""

from concurrent.futures import ThreadPoolExecutor
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tarfile
import tempfile
import time
import urllib.request

import c_headers
import deployment_scope

HOME = Path(__file__).resolve().parent
SPEC = HOME.parents[2] / "spec/mongodb/8.0"
ORIGINS = json.loads((SPEC / "origins.json").read_text())
C_DRIVER = ORIGINS["libmongoc"]
MONGOC = "src/libmongoc/src/mongoc"
CACHE = Path(os.environ.get("CARGO_TARGET_DIR", "/mako-target")) / "mongodb-spec"
VALIDATION = "ietf/draft-fge-json-schema-validation-00.txt"
FAIL_COMMAND = "wiki/The-failCommand-fail-point.md"
CRYPT_SOURCES = ("libmongocrypt/src/mongocrypt.h",
                 "libmongocrypt/src/mongocrypt-ctx-datakey.c",
                 "libmongocrypt/src/mongocrypt-ctx-decrypt.c",
                 "libmongocrypt/src/mongocrypt-ctx-encrypt.c",
                 "libmongocrypt/src/mongocrypt-ctx.c",
                 "libmongocrypt/src/mongocrypt-kek.c",
                 "libmongocrypt/src/mongocrypt-key-broker.c",
                 "libmongocrypt/src/mongocrypt-kms-ctx-private.h",
                 "libmongocrypt/src/mongocrypt-kms-ctx.c",
                 "libmongocrypt/src/mongocrypt-opts.c",
                 "libmongocrypt/test/data/mongocryptd-reply-no-encryption-needed.json",
                 "libmongocrypt/test/test-mongocrypt-ctx-encrypt.c")
RELEASE_FILE = re.compile(r"release/(?:src/mongo/[\w./-]+\.idl|jstests/[\w./-]+\.(?:js|json)"
                          r"|src/mongo/(?:[\w-]+/)*[\w-]+_test\.cpp|src/mongo/bson/bson_depth\.h"
                          r"|src/mongo/base/error_codes\.yml)")


def digest(data):
    return hashlib.sha256(data).hexdigest()


def manifest():
    return parse_manifest((SPEC / "sources.sha256").read_text())


def parse_manifest(text):
    files = {}
    for row in text.splitlines():
        checksum, path = row.split("  ")
        if (not re.fullmatch("[a-f0-9]{64}", checksum) or path in files
                or not (path in (VALIDATION, FAIL_COMMAND, *CRYPT_SOURCES) or RELEASE_FILE.fullmatch(path) or
                        re.fullmatch(r"(manual|drivers|examples/code-examples/tested)/[\w._/-]+", path))
                or set(path.split("/")).intersection({"", ".", ".."})):
            raise ValueError(f"bad source lock entry {row!r}")
        files[path] = checksum
    return files


def obtain(path, url, sha, offline=False):
    """Cache only verified bytes. Concurrent invocations share no temporary files."""
    if path.is_file() and digest(path.read_bytes()) == sha:
        return path
    if offline:
        raise ValueError(f"missing or corrupt source {path}")
    path.parent.mkdir(exist_ok=True, parents=True)
    for retry in range(3):
        try:
            with urllib.request.urlopen(url, timeout=45) as response:
                data = response.read()
            break
        except OSError:
            if retry == 2:
                raise
            time.sleep(2 ** retry)
    if digest(data) != sha:
        raise ValueError(f"SHA-256 mismatch for {url}")
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as temp:
        temp.write(data)
    Path(temp.name).replace(path)
    return path


def wiki_page(path, sha, offline):
    # GitHub's raw wiki endpoint serves only the latest edit. Fetch an
    # immutable revision in a bare repository and read exactly one blob.
    if path.is_file() and digest(path.read_bytes()) == sha:
        return path.read_text()
    if offline:
        raise ValueError(f"missing or corrupt source {path}")
    source = ORIGINS["wiki"]
    revision = source["revision"]
    if source["repository"] != "mongodb/mongo.wiki" or not re.fullmatch("[a-f0-9]{40}", revision):
        raise ValueError("invalid failCommand documentation revision")
    path.parent.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(dir=path.parent) as temp:
        def git(*args):
            return subprocess.check_output(["git", *args], cwd=temp, timeout=60)
        git("init", "--bare", "-q")
        git("fetch", "--quiet", "--depth=1", "https://github.com/mongodb/mongo.wiki.git", revision)
        data = git("show", revision + ":" + Path(FAIL_COMMAND).name)
        if digest(data) != sha:
            raise ValueError("failCommand documentation SHA-256 mismatch")
        blob = Path(temp) / "page.md"
        blob.write_bytes(data)
        blob.replace(path)
    return data.decode()


def fetch(item, offline):
    name, sha = item
    if name in CRYPT_SOURCES:
        # Read the same pinned archive as the explicit C adapter build.
        origin = ORIGINS["libmongocrypt"]
        archive = "libmongocrypt-" + origin["version"]
        path = obtain(CACHE / "explicit" / (archive + ".tar.gz"), origin["url"], origin["sha256"], offline)
        with tarfile.open(path) as source:
            entry = source.getmember(archive + "/" + name.split("/", 1)[1])
            if not entry.isfile():
                raise ValueError("expected a regular library source")
            data = source.extractfile(entry).read()
        if digest(data) != sha:
            raise ValueError(f"SHA-256 mismatch for {name}")
        return data.decode()
    if name == FAIL_COMMAND:
        return wiki_page(CACHE / "source" / name, sha, offline)
    if name == VALIDATION:
        return obtain(CACHE / "source" / name, ORIGINS["ietf"]["url"], sha, offline).read_text()
    group, path = name.split("/", 1)
    # The versioned manual links to examples in the same docs revision.
    source = {**ORIGINS["manual"], "root": "content"} if group == "examples" else ORIGINS[group]
    url = "https://raw.githubusercontent.com/{repository}/{revision}/".format(**source)
    if group == "release":
        version = json.loads((HOME.parent / "reference.json").read_text())["mongodb"]["version"]
        if (source["repository"] != "mongodb/mongo" or source["version"] != version
                or not re.fullmatch("[a-f0-9]{40}", source["revision"]) or not RELEASE_FILE.fullmatch(name)
                or set(path.split("/")).intersection({"", ".", ".."})):
            raise ValueError("invalid release interface source")
    else:
        url += source["root"] + "/"
    return obtain(CACHE / "source" / name, url + path, sha, offline).read_text()


def check_manual_examples(docs):
    link = "manual/code-examples/tested"
    if docs.get(link) != "../../../../code-examples/tested":
        raise ValueError("review the example link in this manual revision")
    includes = {p for name, text in docs.items() if name.startswith("manual/")
                for p in re.findall(r"^\s*\.\. (?:input|output|literalinclude):: /([\w./-]+)", text, re.M)}
    for name in docs:
        if name.startswith("examples/") and name.removeprefix("examples/") not in includes:
            raise ValueError(f"manual no longer includes {name}")


def driver_source(tmp, offline=False):
    archive = obtain(CACHE / "source" / f"driver-{C_DRIVER['version']}.tar.gz",
                     C_DRIVER["url"], C_DRIVER["sha256"], offline)
    with tarfile.open(archive) as tar:
        tar.extractall(tmp, filter="data")
    return Path(tmp) / f"mongo-c-driver-{C_DRIVER['version']}"


def lines_with_numbers(text, pattern):
    for number, line in enumerate(text.splitlines(), 1):
        match = re.match(pattern, line)
        if match:
            yield number, match


def command_index(docs):
    categories = {}
    page = docs["manual/reference/command.txt"]
    for include in ("table-sessions-commands", "atlas-search-commands/atlas-search-command-table"):
        path = f"includes/{include}.rst"
        page = page.replace(f".. include:: /{path}", docs["manual/" + path])
    lines = page.splitlines()
    category = None
    for index, line in enumerate(lines):
        if re.fullmatch(r"(?:~+|-+)", line):
            category = lines[index - 1].strip()
        match = re.match(r"\s*\* - :dbcommand:\x60(\w+)\x60", line)
        if match:
            name = match[1]
            if name in categories or not category:
                raise ValueError(f"ambiguous command category for {name}")
            categories[name] = category
    return categories


def field_tables(page):
    """Keep table boundaries and source positions. Request vs result needs review."""
    lines = page.splitlines()
    tables = []
    for i, line in enumerate(lines):
        header = re.fullmatch(r"(\s*)\* - (?:Fields?|Field Name|Parameter|Argument)\s*", line, re.I)
        if not header:
            continue
        indent = header[1]
        rows = {}
        types = {}
        def next_column(start):
            for cell in lines[start+1:start+7]:
                if cell.startswith(indent + "* - "):
                    break
                if cell.startswith(indent + "  - "):
                    value = cell.strip()[2:].strip().lower()
                    # A union can mark each individual type as an RST literal.
                    return re.sub(r"\x60\x60([a-z][a-z0-9 -]*)\x60\x60", r"\1", value).strip("\x60")
            return ""

        has_types = next_column(i) in ("type", "field type")
        for j in range(i + 1, len(lines)):
            line = lines[j]
            if line.strip() and not line.startswith(indent):
                break
            if not line.startswith(indent + "* - "):
                continue
            cell = line.strip()[4:].strip()
            if cell.startswith(".. _"):
                cell = next((s.strip() for s in lines[j+1:j+5] if s.strip()), "")
            cell = re.sub(r"^:[\w-]+:", "", cell.lstrip("| ")).strip('\x60" ')
            if cell.endswith(".") and j + 1 < len(lines):
                continuation = re.fullmatch(r"\s*\x60\x60(\w+)\x60\x60\s*", lines[j + 1])
                if continuation:
                    cell += continuation[1]
            token = re.fullmatch(r"((?:[\w.$-]|\[n\])+)(?: <[^>]+>)?", cell)
            rows[str(j + 1)] = token[1] if token else None
            if has_types:
                label = next_column(j)
                if re.fullmatch(r"[a-z][a-z0-9, -]{0,39}", label):
                    types[str(j + 1)] = label
        tables.append({"line": i + 1, "rows": rows, **({"types": types} if types else {})})
    return tables


def command_notices(docs, path):
    """Recognize explicit whole-command notices. Preserve their line evidence."""
    page = docs[path]
    name = Path(path).stem
    result = {}

    def evidence(source, pattern):
        match = re.search(pattern, docs[source], re.M)
        if not match:
            raise ValueError(f"missing command notice in {source}")
        return f"{source}#L{docs[source].count(chr(10), 0, match.start()) + 1}"

    internal = rf":dbcommand:`{re.escape(name)}`(?: command)? is an internal\s+command\b"
    if re.search(internal, page):
        result["internal"] = [evidence(path, internal)]
    # The declaration can also start directly with this label, as it
    # does for moveChunk. Exclude later mentions in examples and fields.
    prefix = rf"^\.\. dbcommand:: {re.escape(name)}[ \t]*\n(?:[ \t]*\n)*"
    label = r"^ +Internal administrative command\."
    if match := re.search(prefix + label, page, re.M):
        line = page.count("\n", 0, match.end()) + 1
        result["internal"] = [f"{path}#L{line}"]
    # Require a directive attached to the command. Later output sections
    # can deprecate individual fields while the command remains current.
    deprecated = rf"^\.\. dbcommand:: {re.escape(name)}\s+\.\. deprecated:: (\d+\.\d+)\s*$"
    match = re.search(deprecated, page, re.M)
    if match:
        result["deprecated " + match[1]] = [evidence(path, r"^ +\.\. deprecated:: " + re.escape(match[1]))]
    if "This command is deprecated" in page:
        result["deprecated"] = [evidence(path, r"This command is deprecated")]
    includes = {
        "atlas-search-commands/atlas-only-db-command.rst":
            ("Atlas only", r"This command can only be run on a deployment hosted on\s+:atlas:`MongoDB Atlas"),
        "deprecated-get-set-auditconfig.rst":
            ("deprecated 7.1", r"Deprecated in version 7\.1"),
        "fact-use-aggregation-not-map-reduce.rst":
            ("deprecated 5.0", r"Starting in MongoDB 5\.0, [^\n]+ is\s+deprecated"),
    }
    for filename, (label, pattern) in includes.items():
        directive = r"^ *\.\. include:: /includes/" + re.escape(filename) + r" *$"
        if re.search(directive, page, re.M):
            source = "manual/includes/" + filename
            if source not in docs:
                raise ValueError(f"unlocked command notice in {path}")
            result[label] = [evidence(path, directive), evidence(source, pattern)]
    return result


def command_tables(page, docs):
    """Retain both positions for a direct include. The ledger reviews its role."""
    yield from field_tables(page)
    for line, match in lines_with_numbers(page, r"\s*\.\. include:: /(includes/\S+)\s*$"):
        source = "manual/" + match[1]
        if not Path(source).suffix:
            source += ".rst"
        if source in docs:
            for table in field_tables(docs[source]):
                yield {**table, "source": source, "includeLine": line}


def first_argument(name, docs):
    """Pin a first argument omitted from the command page's field tables."""
    from mongo80 import syntax
    if name in syntax.FIRST:
        source = f"manual/reference/command/{name}.txt"
        line, form, marker = syntax.FIRST[name]
        lines = docs[source].splitlines()
        token = re.escape(name) + r"\s*:\s*" + re.escape(marker) + r",?"
        if not 0 < line <= len(lines) or not re.fullmatch(token, lines[line - 1].strip()):
            raise ValueError(f"changed first argument for {name} on line {line}")
    elif name in syntax.FIRST_RELEASE:
        source, line, form, anchors = syntax.FIRST_RELEASE[name]
        lines = docs[source].splitlines()
        for number, expected in anchors.items():
            if not 0 < number <= len(lines) or lines[number - 1].strip() != expected:
                raise ValueError(f"changed first argument for {name} on line {number}")
    else:
        return {}
    return {"firstArgument": {"path": name, "form": form, "source": source, "line": line}}


def command_rows(docs):
    index = command_index(docs)
    for path, page in sorted(docs.items()):
        if not path.startswith("manual/reference/command/"):
            continue
        [(line, match)] = lines_with_numbers(page, r"\.\. dbcommand:: (\w+)\s*$")
        name = match[1]
        if name != Path(path).stem:
            raise ValueError(f"command page mismatch in {path}")
        category = index.pop(name, None)
        removal = re.search(r"^\s*\*?Removed in MongoDB (\d+\.\d+)\.", page[:1800], re.M)
        notices = command_notices(docs, path)
        removed = removal[1] if removal else None
        yield {"command": name, "line": line, "index": category,
               "deployments": deployment_scope.extract(docs, path, removed),
               **first_argument(name, docs),
               **({"notices": notices} if notices else {}),
               "removed": removed, "tables": list(command_tables(page, docs))}
    if index:
        raise ValueError(f"missing command pages {sorted(index)}")


def syntax_row(name, page):
    """Keep source coordinates and reviewed shapes, without running any shell input."""
    from mongo80 import syntax
    invocation = re.compile(r"\bdb\.(adminCommand|runCommand)\s*\(\s*\{\s*(" +
                            re.escape(name) + r")\s*:")
    match = invocation.search(page)
    if name in syntax.OTHER:
        if match:
            raise ValueError(f"new input template for {name}")
        return {"command": name, "status": syntax.OTHER[name], "inputs": []}
    if not match or name not in syntax.ARGUMENTS:
        raise ValueError(f"unreviewed command template for {name}")
    line = 1 + page.count("\n", 0, match.start(2))
    lines = page.splitlines()
    inputs = [{"line": line, "path": name, "form": syntax.ARGUMENTS[name]}]
    seen = {name}
    for number, slots in syntax.SUPPLEMENT.get(name, {}).items():
        for path, form in slots.items():
            symbol = re.escape(path.split(".")[-1])
            cell = lines[number - 1].strip() if 0 < number <= len(lines) else ""
            if path in seen or not re.search(r"(?<!\w)" + symbol + r"\s*:", cell) and not re.fullmatch(
                    r"\.\. collflag:: " + symbol, cell):
                raise ValueError(f"syntax location changed for {name}.{path} on line {number}")
            seen.add(path)
            item = {"line": number, "path": path, "form": form}
            if (name, number, path) == ("collMod", 481, "writeConcern.w"):
                item.update(sourceCell="w", typeRule="convert_index.concern")
            inputs.append(item)
    return {"command": name, "status": "reviewed template", "invocation": match[1], "inputs": inputs}


def alternate_rows(name, docs):
    from mongo80 import syntax
    path, rule, specs = syntax.ALTERNATE[name]
    lines = docs[path].splitlines()
    for line, field, form, anchor in specs:
        if not 0 < line <= len(lines) or anchor not in lines[line - 1]:
            raise ValueError(f"alternate syntax location changed for {name}.{field} on line {line}")
        yield {"source": path, "line": line, "path": field, "form": form, "rule": rule}


def syntax_rows(docs, commands):
    from mongo80 import syntax
    pages = {c["command"] for c in commands if not c["removed"] and not c["tables"]}
    if pages != set(syntax.ARGUMENTS) | set(syntax.OTHER) or not set(syntax.SUPPLEMENT) <= set(syntax.ARGUMENTS):
        raise ValueError("review the command pages without field tables")
    if set(syntax.ALTERNATE) != set(syntax.OTHER):
        raise ValueError("alternate command syntax inventory mismatch")
    for name in sorted(pages):
        row = syntax_row(name, docs[f"manual/reference/command/{name}.txt"])
        if name in syntax.OTHER:
            row["alternate"] = list(alternate_rows(name, docs))
        yield row


def inconsistency_rows(docs):
    """Bind each documented result shape to its definition and referenced fields."""
    from mongo80 import metadata_checks

    pages = "manual/reference/inconsistency-type/"
    definitions = "manual/includes/inconsistency-type/"
    kinds = {path[len(pages):-4] for path in docs if path.startswith(pages) and path.endswith(".txt")}
    if kinds != metadata_checks.MODELED | metadata_checks.OPEN:
        raise ValueError("review the metadata consistency diagnostic inventory")
    for kind in sorted(kinds):
        path = pages + kind + ".txt"
        content = docs[path]
        source = definitions + kind + ".rst"
        if not docs.get(source) or "/includes/inconsistency-type/" + kind not in content:
            raise ValueError("missing metadata inconsistency definition " + kind)
        layout = re.search(r'\btype:\s*"' + kind + r'",\s*description:\s*"<string>",\s*'
                           r'details:\s*\{(.*?)\n\s*\}', content, re.S)
        if not layout:
            raise ValueError("missing metadata inconsistency format " + kind)
        # MissingRoutingTable spells its second field as collectionUUID <uuid>.
        keys = re.findall(r"(?m)^\s*(\w+)(?=\s*(?::|<uuid>))", layout[1])
        if "namespace" not in keys or len(keys) != len(set(keys)):
            raise ValueError("unrecognized metadata details " + kind)
        lines = [content.count("\n", 0, pos) + 1 for pos in layout.span()]
        yield {"type": kind, "page": path, "lines": lines, "definition": source, "fields": keys,
               "status": "offline" if kind in metadata_checks.MODELED else "open"}


def stable_rows(docs):
    change = "manual/reference/stable-api-changelog.txt"
    excluded = "manual/includes/aggregation/stable-api-unsupported-stages.rst"
    lines = docs[change].splitlines()
    for i, line in enumerate(lines):
        if not line.strip().startswith("* - :"):
            continue
        entry = re.fullmatch(r"\* - :(\w+):\x60~?([^\x60]+)\x60(.*)", line.strip())
        versions = re.fullmatch(r"- MongoDB ([0-9., ]+)", lines[i+2].strip())
        if not entry or lines[i+1].strip() != "- V1" or not versions:
            raise ValueError(f"unreviewed stable API declaration at line {i + 1}")
        yield {"source": change, "line": i + 1, "role": entry[1], "symbol": entry[2],
               "v1": True, "introduced": versions[1].split(", "), "note": entry[3].strip()}
    for i, line in enumerate(docs[excluded].splitlines(), 1):
        match = re.fullmatch(r"- :pipeline:\x60(\$\w+)\x60", line.strip())
        if not match:
            raise ValueError(f"unreviewed stable API exclusion at line {i}")
        yield {"source": excluded, "line": i, "role": "pipeline", "symbol": match[1], "v1": False}


def operator_path(page):
    if page.startswith("expression/"):
        return "manual/reference/" + page
    if page.startswith("window-functions/"):
        return "manual/reference/mql/" + page
    return "manual/reference/operator/" + page


def operator_notices(docs, path):
    """Collect explicit scope and status without inferring executable coverage."""
    page = docs[path]
    name = Path(path).stem
    symbol = re.escape("$" + name)
    result = {}

    def location(file, match):
        return f"{file}#L{docs[file].count(chr(10), 0, match.start()) + 1}"

    def notice(label, pattern):
        if found := re.search(pattern, page, re.M):
            result[label] = [location(path, found)]

    def included(label, filename, pattern):
        directive = r"^ *\.\. include:: /includes/" + re.escape(filename) + r" *$"
        if mention := re.search(directive, page, re.M):
            source = "manual/includes/" + filename
            if source not in docs or not (found := re.search(pattern, docs[source])):
                raise ValueError(f"missing operator notice in {source}")
            result[label] = [location(path, mention), location(source, found)]

    included("deprecated 8.0", "server-side-js-deprecated.rst",
             rf"Starting in MongoDB 8\.0, server-side JavaScript functions\s+[^\n]*`{symbol}`[^\n]*are\s+deprecated\.")
    included("Atlas only", "atlas-search-commands/atlas-only-db-command.rst",
             r"This command can only be run on a deployment hosted on\s+:atlas:`MongoDB Atlas")
    deprecated = rf"^\.\. (?:expression|pipeline|query|group):: {symbol}\s+\.\. deprecated:: (\d+\.\d+)\s*$"
    if found := re.search(deprecated, page, re.M):
        number = page.count("\n", 0, found.start(1)) + 1
        result["deprecated " + found[1]] = [f"{path}#L{number}"]
    notice("Atlas only", rf"The ``{symbol}`` aggregation pipeline stage is only available\s+"
                         r"for\s+collections hosted on :atlas:`MongoDB Atlas")
    notice("Atlas Search index", rf"^``{symbol}`` aggregation pipeline stage performs a full-text search of\s+"
                                 r"the field or fields in an Atlas collection\. The fields must be covered\s+"
                                 r"by an :atlas:`Atlas Search")
    notice("mongos only", r"This aggregation stage is only available on :program:`mongos`\.")
    if name == "interface":
        notice("command index", r"^Aggregation Database Commands and Methods$")
        rows = re.findall(r"^\s*\* - :dbcommand:\x60(\w+)\x60\s*$", page, re.M)
        if rows != ["aggregate", "count", "distinct", "mapReduce"]:
            raise ValueError("review aggregation command index")
    if name == "toggle-logging":
        notice("Atlas procedure", r"^ *:description: Learn how to toggle \$queryStats log output in Atlas,")
        included("Atlas logging policy", "aggregation/queryStats/logging-intro.rst",
                 r"MongoDB records \|queryStats\| operations in the :atlas:\x60deployment logs")
    if name == "queryStats":
        included("unsupported", "aggregation/queryStats/unsupported-warning.rst",
                 r"The \x60\x60\$queryStats\x60\x60 aggregation stage is unsupported")
    return result


def operator_rows(docs):
    roots = ("manual/reference/operator/", "manual/reference/expression/",
             "manual/reference/mql/window-functions/")
    declared = set()
    for path, page in sorted(docs.items()):
        if not path.startswith(roots):
            continue
        key = path.removeprefix("manual/reference/").removeprefix("operator/").removeprefix("mql/")
        if operator_path(key) != path:
            raise ValueError(f"ambiguous operator page {key}")
        forms = lines_with_numbers(
            page, r"\s*\.\. (expression|pipeline|query|group|projection|update|window):: (\$\S*)\s*$")
        declarations = []
        for line, match in forms:
            symbol = (match[1], match[2])
            if symbol in declared:
                raise ValueError(f"duplicate operator declaration {symbol}")
            declarations.append([*symbol, line])
            declared.add(symbol)
        notices = operator_notices(docs, path)
        yield {"page": key, "declarations": declarations, **({"notices": notices} if notices else {})}


def stage_description(docs, name):
    """A stage cited in the index can lack a pipeline directive on its own page."""
    if name not in ("$search", "$searchMeta", "$vectorSearch"):
        return None
    page = "aggregation/" + name[1:] + ".txt"
    source = operator_path(page)
    text = docs.get(source, "")
    marker = "``" + name + "`` aggregation pipeline stage"
    prefix = marker + " performs " if name == "$search" else "The " + marker + " is only available"
    lines = [n for n, line in enumerate(text.splitlines(), 1) if line.lstrip().startswith(prefix)]
    if len(lines) != 1:
        raise ValueError(f"review aggregation stage description for {name}")
    return {"page": page, "source": source + "#L" + str(lines[0])}


def operator_references(docs, operators):
    """Cross-check explicit roles from MQL indexes and their shared tables."""
    pages = {(role, name): op["page"] for op in operators for role, name, _ in op["declarations"]}
    tables = {"manual/includes/" + f for f in (
        "extracts-agg-operators.yaml", "extracts-agg-stages.yaml", "bitwise-operators.rst",
        "agg-operators-accumulators-project.rst", "table-update-with-aggregation-availability.rst",
        "list-update-agg-stages.rst")}
    symbol = re.compile(r":(expression|pipeline|query|group|projection|update|window):`(\$[^\s`]*)`")
    refs = {}
    for source, page in sorted(docs.items()):
        if source not in tables and not (source.startswith("manual/reference/mql/") and
                                         not source.startswith("manual/reference/mql/window-functions/")):
            continue
        for line, text in enumerate(page.splitlines(), 1):
            for role, raw in symbol.findall(text):
                name = raw.replace(r"\<", "<").replace(r"\>", ">")
                refs.setdefault((role, name), set()).add(f"{source}#L{line}")
    for key, locations in sorted(refs.items()):
        entry = {"role": key[0], "symbol": key[1], "references": sorted(locations), "page": pages.get(key)}
        if key[0] == "pipeline" and key not in pages and (description := stage_description(docs, key[1])):
            entry["stageDescription"] = description
        yield entry


def option_rows(root):
    text = (root / MONGOC / "mongoc-opts.c").read_text()
    for match in re.finditer(r"^_mongoc_(\w+)_opts_parse\s*\(.*?^}", text, re.M | re.S):
        options = re.findall(r'bson_iter_key \(&iter\), "(\w+)"', match[0])
        yield {"parser": match[1], "line": text.count("\n", 0, match.start()) + 1,
               "recognizedKeys": options}


def gridfs_rows(docs):
    """Extract byte vectors, file metadata and bucket boundaries from the unified GridFS cases."""
    text = docs["drivers/gridfs/tests/upload.json"]
    for test in json.loads(text)["tests"]:
        upload, files, chunks = test["operations"]
        if [upload["name"], files["name"], chunks["name"]] != ["upload", "find", "find"]:
            raise ValueError("unexpected GridFS upload sequence")
        args = upload["arguments"]
        payload = bytes.fromhex(args["source"]["$$hexBytes"])
        size = args["chunkSizeBytes"]
        row, = files["expectResult"]
        meta = args.get("metadata")
        reference = {"$$matchesEntity": upload["saveResultAsEntity"]}
        if (type(size) is not int or size < 1 or row["length"] != len(payload) or row["chunkSize"] != size
                or row["filename"] != args["filename"] or row.get("metadata") != meta or row["_id"] != reference
                or row["uploadDate"] != {"$$type": "date"}):
            raise ValueError("inconsistent GridFS file metadata")
        parts = []
        for n, chunk in enumerate(chunks["expectResult"]):
            data = chunk["data"]["$binary"]
            if chunk["files_id"] != reference or chunk["n"] != n or data["subType"] != "00":
                raise ValueError("inconsistent GridFS chunk identity")
            parts.append(base64.b64decode(data["base64"], validate=True))
        if parts != [payload[i:i + size] for i in range(0, len(payload), size)]:
            raise ValueError("inconsistent GridFS chunk data")
        source = text.index(json.dumps(test["description"]))
        yield {"line": text.count("\n", 0, source) + 1, "filename": row["filename"],
               "data": payload.hex(), "size": size, "metadata": meta,
               "legacyDigest": row["md5"]["$$unsetOrMatches"]}


def gridfs_downloads(docs):
    """Normalize the four client-error cases on the same published three-chunk file."""
    text = docs["drivers/gridfs/tests/download.json"]
    suite = json.loads(text)
    files, chunks = (entry["documents"] for entry in suite["initialData"])
    cases = suite["tests"]
    read, = cases[4]["operations"]
    identity = read["arguments"]["id"]
    file, = (d for d in files if d["_id"] == identity)
    size = file["chunkSize"]
    expected = bytes.fromhex(read["expectResult"]["$$matchesHexBytes"])

    def decode(doc):
        binary = doc["data"]["$binary"]
        if binary["subType"] != "00":
            raise ValueError("expected generic GridFS bytes")
        return base64.b64decode(binary["base64"], validate=True)

    parts = {doc["n"]: decode(doc) for doc in chunks if doc["files_id"] == identity}
    if (parts != {i // size: expected[i:i + size] for i in range(0, len(expected), size)}
            or len(expected) != file["length"]):
        raise ValueError("inconsistent GridFS download vector")
    for case in cases[6:10]:
        change, download = case["operations"]
        if (download["name"] != "download" or download["arguments"]["id"] != identity
                or download["expectError"] != {"isClientError": True}):
            raise ValueError("expected a GridFS download client error")
        updates = change["arguments"]
        operations = ([next(iter(r.items())) for r in updates["requests"]] if change["name"] == "bulkWrite"
                      else [(change["name"], updates)])
        changes = []
        for name, args in operations:
            selector = args["filter"]
            n = selector["n"]
            if selector != {"files_id": identity, "n": n} or n not in parts or name not in ("deleteOne", "updateOne"):
                raise ValueError("unexpected GridFS fault")
            data = None if name == "deleteOne" else decode(args["update"]["$set"])
            if data is not None and len(data) == len(parts[n]):
                raise ValueError("expected a chunk size mismatch")
            changes.append({"n": n, "data": data.hex() if data is not None else None})
        source = text.index(json.dumps(case["description"]))
        yield {"line": text.count("\n", 0, source) + 1, "id": identity["$oid"], "size": size,
               "data": expected.hex(), "filename": file["filename"], "changes": changes}


def source_lines(docs, driver, rules):
    """Carry source bounds into the offline checker without shipping upstream text."""
    for path, body in sorted(docs.items()):
        yield {"source": path, "lines": len(body.splitlines())}
    files = {ref.split("#")[0] for rule in rules.values() for ref in rule["evidence"]
             if ref.startswith("libmongoc/")}
    for path in sorted(files):
        body = (driver / path.split("/", 1)[1]).read_text()
        yield {"source": path, "lines": len(body.splitlines())}


def bson_tags(docs, root):
    """Reconcile signed manual selectors with the bytes defined in libbson."""
    from mongo80 import bson_cases, bson_types

    manual = docs["manual/includes/fact-bson-types.rst"].splitlines()
    header = (root / "src/libbson/src/bson/bson-types.h").read_text().splitlines()
    values = {}
    for number, line in enumerate(header, 1):
        item = re.fullmatch(r" *(BSON_TYPE_\w+) = (0x\w+),", line)
        if item and item[1] != "BSON_TYPE_EOD":
            tag = int(item[2], 16)
            if tag in values:
                raise ValueError("duplicate BSON tag in libbson")
            values[tag] = (item[1], number)
    active = {bson_types.name(row["v"]) for row in bson_cases.typed() if "v" in row}
    if active != set(bson_types.CODES.values()):
        raise ValueError("native type sample coverage changed")
    rows = []
    for i, title in enumerate(manual):
        if not title.startswith("   * - ") or not re.fullmatch(r" +- -?\d+", manual[i + 1]):
            continue
        code = int(manual[i + 1].split()[-1])
        alias = json.loads(manual[i + 2].split("- ", 1)[1])
        if not -1 <= code <= 127 or code % 256 not in values:
            raise ValueError("unrecognized manual BSON selector")
        symbol, number = values.pop(code % 256)
        deprecated = "Deprecated" in manual[i + 3]
        if alias in active and bson_types.CODES.get(code) != alias:
            raise ValueError("native type selector disagrees with the manual")
        if not deprecated and alias not in active:
            raise ValueError("missing ordinary BSON type")
        rows.append({"alias": alias, "selector": code, "byte": code % 256, "symbol": symbol,
                     "manualLine": i + 1, "headerLine": number, "deprecated": deprecated,
                     "witness": "bson_native" if alias in active else None})
    if values or active - {r["alias"] for r in rows} or len(rows) != 21:
        raise ValueError("incomplete BSON type inventory")
    return rows


def case_rows(root):
    tests = root / "src/libmongoc/tests/json"
    for path in sorted(tests.rglob("*.json")):
        data = json.loads(path.read_text())
        if not isinstance(data, dict) or "schemaVersion" not in data or "tests" not in data:
            continue
        operations = sorted({op["name"] for case in data["tests"] for op in case["operations"]})
        yield {"suite": path.relative_to(tests).as_posix(), "schema": data["schemaVersion"],
               "tests": len(data["tests"]), "operations": operations}


def vector_declarations(root):
    """Track the typed views, array conversions and packed write used by local programs."""
    kinds = ("int8", "float32", "packed_bit")
    functions = {f"bson_{pattern.format(k)}" for k in kinds for pattern in (
        "vector_{}_const_view_from_iter", "append_array_from_vector_{}", "append_vector_{}_from_array")}
    functions.add("bson_append_vector_packed_bit_uninit")
    path = "src/libbson/src/bson/bson-vector.h"
    text = (root / path).read_text()
    for name in sorted(functions | {"bson_vector_packed_bit_view_write_packed"}):
        inline = name not in functions
        prefix = r"static BSON_INLINE bool" if inline else r"BSON_EXPORT\(bool\)"
        matches = list(re.finditer(r"^" + prefix + r"\s+" + name + r"\(([^)]*)\)\s*"
                                   + ("{" if inline else ";"), text, re.M))
        if len(matches) != 1:
            raise ValueError(f"missing or repeated vector declaration {name}")
        item, = matches
        yield {"name": name, "return": "bool", "arguments": " ".join(item[1].split()), "inline": inline,
               "path": path, "line": text.count("\n", 0, item.start()) + 1}


def bson_time_declarations(root):
    """Verify the public signatures used by the separate local libbson programs."""
    symbols = {"bson-oid.h": {"bson_oid_is_valid", "bson_oid_init_from_string", "bson_oid_to_string",
                              "bson_oid_get_time_t", "bson_oid_init"},
               "bson-context.h": {"bson_context_new", "bson_context_get_default", "bson_context_destroy"},
               "bson.h": {"bson_append_date_time"}, "bson-iter.h": {"bson_iter_date_time"}}
    declaration = re.compile(r"^BSON_EXPORT\((\w+(?: \*)?)\)\s+(bson_\w+)\(([^;]+?)\);", re.M)
    for filename, required in symbols.items():
        path = "src/libbson/src/bson/" + filename
        text = (root / path).read_text()
        seen = set()
        for item in declaration.finditer(text):
            if item[2] not in required:
                continue
            if item[2] in seen:
                raise ValueError("duplicate libbson time declaration")
            seen.add(item[2])
            yield {"name": item[2], "return": item[1], "arguments": " ".join(item[3].split()),
                   "path": path, "line": text.count("\n", 0, item.start()) + 1}
        if seen != required:
            raise ValueError(f"missing libbson time declarations {sorted(required - seen)}")


def oid_examples(root):
    from mongo80 import calendar
    from mongo80.terms import ObjectId

    path = "src/libbson/tests/test-oid.c"
    text = (root / path).read_text()
    pattern = (r'bson_oid_init_from_string\(&oid, "([0-9A-Fa-f]{24})"\);\s+'
               r'str = get_time_as_string\(&oid\);\s+ASSERT_CMPSTR\(str, "([^"]+)"\);')
    found = list(re.finditer(pattern, text))
    if len(found) != 4:
        raise ValueError("unexpected set of libbson ObjectId time examples")
    for item in found:
        oid = ObjectId(bytes.fromhex(item[1]))
        epoch = calendar.instant(oid, set())
        if calendar.civil(epoch).utc_text() != item[2].removesuffix("Z") + ".000Z":
            raise ValueError(f"ObjectId timestamp mismatch for {item[1]}")
        yield {"path": path, "line": text.count("\n", 0, item.start()) + 1,
               "objectId": item[1], "utc": item[2], "milliseconds": epoch}


def derivative_examples(docs):
    from mongo80 import calendar, series

    path = "manual/reference/mql/window-functions/derivative.txt"
    text = docs[path]
    inputs = re.findall(r'truckID: "1", timeStamp: new Date\( "([^"]+)" \), miles: ([\d.]+)', text)
    results = re.findall(r'"truckID" : "1",\s+"timeStamp" : ISODate\("([^"]+)"\), '
                         r'"miles" : ([\d.]+),\s+"truckAverageSpeed" : ([\d.]+)', text)
    if len(inputs) != 4 or len(results) != 3 or 'unit: "hour"' not in text:
        raise ValueError("review the derivative example")
    for (t0, a), (t1, b), (stamp, height, speed) in zip(inputs[:-1], inputs[1:], results, strict=True):
        elapsed = calendar.parse_text(t1).value - calendar.parse_text(t0).value
        if (stamp, height) != (t1, b) or series.slope(float(a), float(b), elapsed, 3600000) != float(speed):
            raise ValueError("hourly derivative does not satisfy the published example")
        yield {"start": float(a), "end": float(b), "milliseconds": elapsed, "hourly": float(speed)}


def hashed_examples(docs):
    operator = docs["manual/reference/operator/aggregation/toHashedIndexKey.txt"]
    index = docs["manual/core/indexes/index-types/index-hashed.txt"]
    strings = re.findall(r'val: "([^"]+)"', operator)
    values = re.findall(r"""val: '([^']+)', hashedVal: Long\("(-?\d+)"\)""", operator)
    if len(values) != 1 or strings != [values[0][0]] or '$toHashedIndexKey: "$val"' not in operator:
        raise ValueError("review the published hashed-index string result")
    yield {"input": strings[0], "long": int(values[0][1])}
    block = index.split("uses the same hash to store the", 1)
    nums = [float(x) for x in re.findall(r"\x60\x60(\d+\.\d+)\x60\x60", block[-1].split("This is", 1)[0])]
    if len(block) != 2 or len(nums) != 3 or len(set(map(int, nums))) != 1:
        raise ValueError("review the documented numeric index-key conversion")
    yield {"equivalent": nums, "whole": int(nums[0])}


def split_examples(docs):
    manual = docs["manual/reference/operator/aggregation/changeStreamSplitLargeEvent.txt"]
    driver = docs["drivers/change-streams/tests/README.md"].split("19. Validate that large ", 1)[-1]
    fields = re.findall(r'largeField: "(.)"\.repeat\( (\d+) \* 1024 \* 1024 - (\d+) \)', manual)
    markers = re.findall(r"splitEvent: \{ fragment: (\d+), of: (\d+) \}", manual)
    sizes = re.findall(r"^\s*(\d{8})\s*$", manual, re.M)
    if (len(fields) != 2 or fields[0][1:] != fields[1][1:] or len(sizes) != 1
            or markers != [("1", "3"), ("2", "3"), ("3", "3")]):
        raise ValueError("review the manual split-event example")
    n = int(fields[0][1]) * (1 << 20) - int(fields[0][2])
    yield {"form": "manual", "chars": [x[0] for x in fields], "size": n, "encoded": int(sizes[0]),
           "fragments": [dict(fragment=int(i), of=int(total)) for i, total in markers]}
    fields = re.findall(r'"value": "(.)"\*(\d+)\*1024\*1024', driver)
    markers = re.findall(r'"fragment": (\d+), "of": (\d+)', driver)
    if (len(fields) != 2 or fields[0][1] != fields[1][1] or markers != [("1", "2"), ("2", "2")]
            or ">=7.0" not in driver or "fullDocumentBeforeChange=required" not in driver
            or '"$changeStreamSplitLargeEvent": {}' not in driver):
        raise ValueError("review driver change-stream test 19")
    yield {"form": "driver", "chars": [x[0] for x in fields], "size": int(fields[0][1]) * (1 << 20),
           "fragments": [dict(fragment=int(i), of=int(total)) for i, total in markers]}


def accumulator_examples(docs):
    root = "examples/code-examples/tested/command-line/mongosh/aggregation/accumulators/accumulator/"
    manual = docs["manual/reference/operator/aggregation/accumulator.txt"]
    tables = []
    for label, op in (("implement-avg", "$accumulator"), ("avg-equivalent", "$avg")):
        script, result = (label + ".snippet." + label + ".js", label + "-output.sh")
        text = docs[root + script]
        if (script not in manual or result not in manual or op + ":" not in text
                or '"$imdb.rating"' not in text or '_id: "$rated"' not in text):
            raise ValueError("review the published average pipeline")
        values = re.findall(r"_id: '([^']+)',\s+avgRating: (\d+\.\d+)", docs[root + result])
        if len(values) != 4 or len(dict(values)) != 4:
            raise ValueError("review the published rating groups")
        tables.append(dict(values))
    # Preserve the exact published digits of both examples. The movie data
    # are external and the examples make no bitwise equality guarantee.
    for rating, mean in tables[0].items():
        yield {"rating": rating, "script": mean, "builtin": tables[1][rating]}


def score_examples(docs):
    from mongo80 import quantiles
    from mongo80.terms import check

    base = "examples/code-examples/tested/command-line/mongosh/aggregation/expressions/"
    median, pct = base + "median/", base + "percentile/"
    query = docs[pct + "score-percentiles-per-student.js"]
    if ("$median:" not in docs[median + "median-test-scores.js"] or "$percentile:" not in query
            or docs[median + "load-data.js"] != docs[pct + "load-data.js"]):
        raise ValueError("review score examples")
    ps = json.loads(re.search(r"\bp: (\[[^\]]+\])", query)[1])
    scores = dict(re.findall(r'studentId: "(\d+)", scores: (\[[^\]]+\])', docs[pct + "load-data.js"]))
    central = dict(re.findall(r"studentId: '(\d+)', testMedians: (\d+)", docs[median + "median-test-scores-output.sh"]))
    quartiles = dict(re.findall(r"studentId: '(\d+)', testPercentiles: (\[[^\]]+\])",
                                docs[pct + "score-percentiles-per-student-output.sh"]))
    if len(scores) != 5 or not scores.keys() == central.keys() == quartiles.keys():
        raise ValueError("unexpected score rows")
    for key, text in scores.items():
        data = json.loads(text)
        result = json.loads(quartiles[key])
        check(quantiles.calculate("$median", [0.5], data), int(central[key]), {})
        check(quantiles.calculate("$percentile", ps, data), result, {})
        yield {"scores": data, "p": ps, "median": int(central[key]), "percentiles": result}


def schema_rows(docs):
    page = docs["manual/reference/operator/query/jsonSchema.txt"]
    intro = docs["manual/includes/schema-validation/json-schema-intro.rst"]
    draft = Path(VALIDATION).stem
    if (".. include:: /includes/schema-validation/json-schema-intro.rst" not in page
            or f"https://tools.ietf.org/html/{draft}>" not in intro
            or draft not in docs[VALIDATION][:600]
            or not ORIGINS["ietf"]["url"].endswith("/" + draft + ".txt")):
        raise ValueError("review the manual's JSON Schema draft reference")
    table, omissions = page.split(".. _json-schema-omission:")
    seen = set()
    for item in re.finditer(r"^   \* - (\w+)\s*\n     - ([^\n]+)\n     - ([^\n]+)", table, re.M):
        name, applies, form = [part.strip() for part in item.groups()]
        if name == "Keyword":
            continue
        if name in seen:
            raise ValueError("duplicate JSON Schema keyword " + name)
        seen.add(name)
        yield {"keyword": name, "applies": applies, "form": form, "line": page.count("\n", 0, item.start()) + 1}
    offset = page.index(omissions)
    for item in re.finditer(r"^  - ``([\w$]+)``[ \t]*$", omissions, re.M):
        key = item[1]
        if key in seen:
            raise ValueError("conflicting JSON Schema keyword " + key)
        seen.add(key)
        yield {"keyword": key, "omitted": True, "line": page.count("\n", 0, offset + item.start()) + 1}


def collection_setup(suite):
    initial, = suite["initialData"]
    database, collection = initial["databaseName"], initial["collectionName"]
    if initial["documents"] or suite["createEntities"] != [
            {"client": {"id": "client0", "observeEvents": ["commandStartedEvent"]}},
            {"database": {"id": "database0", "client": "client0", "databaseName": database}},
            {"collection": {"id": "collection0", "database": "database0", "collectionName": collection}}]:
        raise ValueError("unreviewed collection setup")
    return database, collection


def clustered_rows(text):
    """Require consistent definitions across operations, events and returned catalog rows."""
    suite = json.loads(text)
    if (suite["schemaVersion"] != "1.4" or len(suite["tests"]) != 3
            or suite["runOnRequirements"] != [{"minServerVersion": "5.3", "serverless": "forbid"}]):
        raise ValueError("unreviewed clustered suite scope")
    database, name = collection_setup(suite)
    for i, test in enumerate(suite["tests"]):
        drop, create, assertion = test["operations"]
        fields = create["arguments"]["clusteredIndex"]
        if (set(test) != {"description", "operations", "expectEvents"}
                or drop != {"name": "dropCollection", "object": "database0", "arguments": {"collection": name}}
                or create != {"name": "createCollection", "object": "database0",
                              "arguments": {"collection": name, "clusteredIndex": fields}}
                or fields["key"] != {"_id": 1} or type(fields["key"]["_id"]) is not int
                or fields["unique"] is not True or not fields["name"]):
            raise ValueError("unreviewed clustered creation")
        commands = [{"drop": name}, {"create": name, "clusteredIndex": fields}]
        definition = {**fields, "v": {"$$type": ["int", "long"]}}
        if i == 0:
            expected = {"name": "assertCollectionExists", "object": "testRunner",
                        "arguments": {"databaseName": database, "collectionName": name}}
        elif i == 1:
            args = {"filter": {"name": {"$eq": name}}}
            expected = {"name": "listCollections", "object": "database0", "arguments": args,
                        "expectResult": [{"name": name, "options": {"clusteredIndex": definition}}]}
            commands.append({"listCollections": 1, **args})
        else:
            expected = {"name": "listIndexes", "object": "collection0",
                        "expectResult": [{**definition, "clustered": True}]}
            commands.append({"listIndexes": name})
        events = [{"commandStartedEvent": {"command": cmd, "databaseName": database}} for cmd in commands]
        if assertion != expected or test["expectEvents"] != [{"client": "client0", "events": events}]:
            raise ValueError("inconsistent clustered catalog example")
        line = text.count("\n", 0, text.index(json.dumps(test["description"]))) + 1
        yield {"line": line, "case": i, "fields": fields, "assertion": assertion["name"]}


def storage_examples(root):
    base = root / "src/libmongoc/tests"
    collection = (base / "test-mongoc-database.c").read_text()
    db_case = collection.split("test_create_collection(void)\n{", 1)[1].split("\n}", 1)[0]
    shape = {field: int(value) for field, value in re.findall(
        r'BSON_APPEND_INT32\(&options, "(\w+)", (\d+)\)', db_case)}
    if (set(shape) != {"size", "max"} or 'BSON_APPEND_BOOL(&options, "capped", true)' not in db_case
            or 'BSON_APPEND_DOCUMENT_BEGIN(&options, "storageEngine", &storage_opts)' not in db_case
            or 'BSON_APPEND_DOCUMENT_BEGIN(&storage_opts, "wiredTiger", &wt_opts)' not in db_case
            or "mongoc_database_create_collection(database, name, &options, &error)" not in db_case
            or "mongoc_collection_drop(collection, &error)" not in db_case):
        raise ValueError("review C collection storage options")
    config, = re.findall(r'BSON_APPEND_UTF8\(&wt_opts, "configString", "([^"]+)"\)', db_case)
    coll = (base / "test-mongoc-collection.c").read_text()
    case = coll.split("test_index_storage(void)\n{", 1)[1].split("\n}", 1)[0]
    key, = re.findall(r'bson_append_int32\(&keys, "(\w+)", -1, 1\)', case)
    options, = re.findall(r'&keys, tmp_bson\(BSON_STR\((\{.*?\})\)\)', case)
    engine = {"wiredTiger": {"configString": config}}
    if (config != "block_compressor=zlib" or json.loads(options) != {"storageEngine": engine}
            or 'strcmp("wiredTiger", engine) != 0' not in case
            or "mongoc_collection_create_indexes_with_opts(collection, &im, 1, NULL, NULL, &error)" not in case):
        raise ValueError("review C per-index storage options")
    yield {"options": {**shape, "capped": True, "storageEngine": engine}, "keys": {key: 1},
           "indexOptions": json.loads(options), "indexPrerequisite": "wiredTiger"}


def wildcard_products(docs):
    text = docs["manual/core/indexes/index-types/index-wildcard/create-wildcard-index-multiple-fields.txt"]
    records, = re.findall(r"db\.products\.insertMany\(\s*(\[.*?\])\s*\)", text, re.S)
    products = json.loads(records)
    projections = [json.loads(p) for p in re.findall(
        r'db\.products\.createIndex\(\s*\{\s*"\$\*\*" : 1\s*\},\s*\{\s*"wildcardProjection" : (\{[^}]+\})', text)]
    queries = [json.loads(q) for q in re.findall(r'db\.products\.find\s*\(\s*(\{[^}]+\})', text)]
    if (len(products) != 3 or any("_id" in p for p in products) or len(queries) != 5
            or projections != [{"attributes.size": 1, "attributes.color": 1}, {"attributes.memory": 0}]
            or queries[:2] != queries[4:2:-1] or queries[2] != {"item": "milk"}):
        raise ValueError("review wildcard products and projections")
    yield {"products": products, "projections": projections, "queries": queries[:3]}


def clustered_dates(docs):
    from mongo80 import calendar

    prefix = "examples/code-examples/tested/command-line/mongosh/collections/clustered/"
    def example(group, name):
        return docs[f"{prefix}{group}/{name}.snippet.{name}.js"]
    for group, file, name in (("create", "run-command", "products"), ("date-key", "create-orders", "orders")):
        source = example(group, file)
        if (f'"{name}"' not in source or
                'clusteredIndex: { "key": { _id: 1 }, "unique": true, "name": "' + name + ' clustered key" }'
                not in source):
            raise ValueError("review clustered index declarations")
    dates = re.findall(r'ISODate\( "([^"]+)" \), "quantity": (\d+), "totalOrderPrice": (\d+)',
                       example("date-key", "insert-orders"))
    bound, = re.findall(r'\$gt: ISODate\( "([^"]+)" \)', example("date-key", "find-by-date"))
    page = docs["manual/core/clustered-collections.txt"]
    output, = re.findall(r'ISODate\( "([^"]+)" \),\s+quantity: (\d+),\s+totalOrderPrice: (\d+)', page)
    def order(values):
        stamp, units, price = values
        return {"_id": calendar.parse_text(stamp).value, "quantity": int(units), "totalOrderPrice": int(price)}
    rows = [order(row) for row in dates]
    limit = calendar.parse_text(bound).value
    if len(rows) != 3 or [r for r in rows if r["_id"] > limit] != [order(output)] or rows[1]["_id"] != limit:
        raise ValueError("review the clustered date query")
    yield {"documents": rows, "bound": limit, "result": order(output)}


def time_series_rows(text):
    """Cross-check every published operation, result and monitored request."""
    suite = json.loads(text)
    if (suite["schemaVersion"] != "1.0" or suite["runOnRequirements"] != [{"minServerVersion": "5.0"}]
            or len(suite["tests"]) != 3):
        raise ValueError("unreviewed time series suite scope")
    database, collection = collection_setup(suite)
    for i, test in enumerate(suite["tests"]):
        if test.get("runOnRequirements") != ([{"minServerVersion": "7.0"}] if i == 2 else None):
            raise ValueError("unreviewed time series version")
        drop, create, exists, *data = test["operations"]
        options = dict(create["arguments"])
        if (drop != {"name": "dropCollection", "object": "database0", "arguments": {"collection": collection}}
                or create["name"] != "createCollection" or create["object"] != "database0"
                or set(create) != {"name", "object", "arguments"} or options.pop("collection") != collection
                or exists != {"name": "assertCollectionExists", "object": "testRunner",
                              "arguments": {"databaseName": database, "collectionName": collection}}
                or len(data) != (2 if i == 1 else 0)):
            raise ValueError("unreviewed time series operation")
        commands = [{"drop": collection}, {"create": collection, **options}]
        documents = result = []
        if data:
            insert, find = data
            documents, result = insert["arguments"]["documents"], find["expectResult"]
            if (insert != {"name": "insertMany", "object": "collection0", "arguments": {"documents": documents}}
                    or find != {"name": "find", "object": "collection0", "arguments": {"filter": {}, "sort": {"time": 1}},
                                "expectResult": result} or len(documents) != 2
                    or documents[0]["_id"] != documents[1]["_id"]
                    or sorted(documents, key=lambda d: int(d["time"]["$date"]["$numberLong"])) != result):
                raise ValueError("inconsistent time series measurements")
            commands.extend(({"insert": collection, "documents": documents}, {"find": collection, **find["arguments"]}))
        monitor, = test["expectEvents"]
        if monitor["client"] != "client0":
            raise ValueError("unexpected time series client")
        for command, event in zip(commands, monitor["events"], strict=True):
            started = event["commandStartedEvent"]
            if (started["command"] != command or started.get("databaseName", database) != database
                    or set(started) - {"command", "databaseName"}):
                raise ValueError("inconsistent time series event")
        line = text.count("\n", 0, text.index(json.dumps(test["description"]))) + 1
        yield {"line": line, "case": i, "options": options, "documents": documents, "result": result}


def search_index_rows(root):
    """Derive the 8.0 replica request and rejection examples from the pinned unified suites."""
    folder = root / "src/libmongoc/tests/json/index-management"
    for path in sorted(folder.glob("*SearchIndex*.json")):
        suite = json.loads(path.read_text())
        if suite["schemaVersion"] != "1.4" or "initialData" in suite or suite["createEntities"] != [
                {"client": {"id": "client0", "useMultipleMongoses": False, "observeEvents": ["commandStartedEvent"]}},
                {"database": {"id": "database0", "client": "client0", "databaseName": "database0"}},
                {"collection": {"id": "collection0", "database": "database0", "collectionName": "collection0"}}]:
            raise ValueError(f"unreviewed search entities in {path.name}")
        def applies(condition):
            lower = tuple(map(int, condition.get("minServerVersion", "0.0.0").split(".")))
            upper = tuple(map(int, condition.get("maxServerVersion", "999.0.0").split(".")))
            return lower <= (8, 0, 0) <= upper and "replicaset" in condition["topologies"]
        if not any(applies(c) for c in suite["runOnRequirements"]):
            raise ValueError(f"no replica scope in {path.name}")
        for position, test in enumerate(suite["tests"]):
            operation, = test["operations"]
            monitor, = test["expectEvents"]
            event, = monitor["events"]
            error = operation["expectError"]
            if (set(test) != {"description", "operations", "expectEvents"}
                    or set(operation) - {"name", "object", "arguments", "expectError"}
                    or monitor["client"] != "client0" or set(monitor) != {"client", "events"}
                    or set(event) != {"commandStartedEvent"} or set(event["commandStartedEvent"]) != {"command"}
                    or operation["object"] != "collection0" or error.get("isError") is not True
                    or set(error) - {"isError", "errorContains"} or "runOnRequirements" in test):
                raise ValueError(f"unreviewed driver operation in {path.name}")
            command = event["commandStartedEvent"]["command"]
            if next(iter(command.values())) != "collection0" or command.get("$db", "database0") != "database0":
                raise ValueError(f"unreviewed event scope in {path.name}")
            yield {"file": path.relative_to(root).as_posix(), "position": position,
                   "operation": operation["name"], "arguments": operation.get("arguments", {}),
                   "error": error, "event": command}


def inventory(offline, write):
    files = manifest()
    with ThreadPoolExecutor(max_workers=6) as pool:
        docs = dict(zip(files, pool.map(lambda pair: fetch(pair, offline), files.items()), strict=True))
    check_manual_examples(docs)
    with tempfile.TemporaryDirectory() as tmp:
        root = driver_source(tmp, offline)
        from contract import rulebook
        import decimal_corpus
        import examples
        import published_bulk
        import published_bulk_failures
        import published_reads
        import published_api
        import published_monitor
        import published_logs
        import published_selection
        import published_topology
        import published_cmap
        import published_pool_events
        import published_auth_retries
        import published_auth_monitor
        import published_balance
        import published_balanced_logs
        import published_vault
        import published_recovery
        import published_primary
        import published_runner
        import published_runner_callbacks
        import published_runner_crud
        import published_runner_grid
        import published_runner_retries
        import published_runner_sensitive
        import published_runner_sessions
        import published_runner_transactions
        import published_runner_watches
        import published_management
        import published_grid_ids
        import published_grid_retries
        import published_concern_errors
        import published_retry_writes
        import published_retry_bulk
        import published_overload
        import published_overload_txn
        import published_pinning
        import published_pin_statements
        import published_watches
        import published_watch_scope
        import published_watch_changes
        import published_causal
        import published_snapshot
        import published_snapshot_errors
        import published_implicit
        import published_commits
        import published_txn_writes
        import published_txn_faults
        import published_search
        import published_keys
        import published_hints
        import published_output
        import published_crud
        import crud_declarations
        import crud_prose
        import stream_prose
        import session_prose
        import transaction_prose
        import vector_cases
        import bson_api
        import corpus_cases
        import retry_prose
        import adaptive_prose
        import driver_scope
        import published_updates
        import published_responses
        import unified
        import write_concern_tables
        import mode_tables
        import default_tables
        rules = rulebook(docs, root)
        rulebook(docs, root, prerequisites=True)
        header = (root / MONGOC / "mongoc-client-private.h").read_text()
        wire = int(re.search(r"^#define WIRE_VERSION_8_0 (\d+)", header, re.M)[1])
        table = docs["drivers/wireversion-featurelist/wireversion-featurelist.md"]
        if not re.search(rf"^\|\s*8\.0\s*\|\s*{wire}\s*\|", table, re.M):
            raise ValueError("wire version sources disagree")
        operators = list(operator_rows(docs))
        commands = list(command_rows(docs))
        write_concern_tables.attach(commands, docs)
        mode_tables.attach(commands, docs)
        default_tables.attach(commands, docs)
        headers, functions = c_headers.inventory(root)
        crud_types = crud_declarations.extract(docs)
        crud_bindings = crud_declarations.bind(crud_types, functions)
        audited = list(examples.extract(root))
        crud_inputs = list(published_crud.promote(root, audited))
        api_inputs = list(published_api.promote(root, audited, list(stable_rows(docs))))
        def vectors(module, *, extractor="extract"):
            for vector, audit in getattr(module, extractor)(root):
                audited.append(audit)
                if vector is not None:
                    yield vector

        batch_inputs = list(vectors(published_bulk))
        api_transactions = list(vectors(published_api))
        monitored = list(vectors(published_monitor))
        monitored_writes = list(vectors(published_monitor, extractor="writes"))
        monitored_batches = list(vectors(published_monitor, extractor="commands"))
        command_logs = list(vectors(published_logs))
        selection_logs = list(vectors(published_selection))
        audited.extend(published_selection.ordinary(root))
        audited.extend(published_topology.lifecycles(root))
        audited.extend(published_topology.modes(root))
        audited.extend(published_topology.logs(root))
        audited.extend(published_pool_events.extract(root))
        audited.extend(published_auth_retries.extract(root))
        audited.extend(published_auth_monitor.extract(root))
        audited.extend(published_balance.extract(root))
        audited.extend(published_balanced_logs.extract(root))
        import published_oidc
        audited.extend(published_oidc.extract(root))
        import published_queryable
        qe_inputs = published_queryable.inputs(root)
        import published_qe_crud
        import published_qe_fields
        import published_qe_equality
        import published_qe_compact
        import published_classic
        import published_classic_providers
        import published_classic_special
        import published_classic_types
        qe_inputs[0]["classic"] = published_classic.vectors(root)
        qe_inputs[0]["classicAWS"] = published_classic.fixtures(root)
        qe_inputs[0]["classicProviders"] = published_classic_providers.vectors(root)
        qe_inputs[0]["classicSpecial"] = published_classic_special.vectors(root)
        qe_inputs[0]["classicTypes"] = published_classic_types.vectors(root)
        qe_inputs[0]["compaction"] = published_qe_compact.vectors(root)
        qe_inputs[0]["equality"] = published_qe_equality.vectors(root)
        qe_inputs[0]["rangeVectors"] = published_qe_crud.vectors(root)
        qe_inputs[0]["examples"] = published_qe_fields.examples(root)
        audited.extend(published_queryable.extract(root, qe_inputs))
        vault_inputs = published_vault.inputs(root)
        import published_explicit
        vault_inputs[0].update(published_explicit.inputs(root))
        import published_vault_writes
        vault_inputs[0].update(published_vault_writes.inputs(root))
        audited.extend(published_vault_writes.extract(root, vault_inputs))
        audited.extend(published_explicit.extract(root, vault_inputs))
        audited.extend(published_vault.extract(root, vault_inputs))
        audited.extend(published_recovery.handshakes(root))
        audited.extend(published_primary.extract(root))
        audited.extend(published_runner.extract(root))
        audited.extend(published_runner_callbacks.extract(root))
        audited.extend(published_runner_grid.extract(root))
        audited.extend(published_runner_retries.extract(root))
        audited.extend(published_runner_sensitive.extract(root))
        audited.extend(published_runner_sessions.extract(root))
        audited.extend(published_runner_transactions.extract(root))
        audited.extend(published_runner_watches.extract(root))
        discovery_logs = list(vectors(published_logs, extractor="discovery"))
        audited.extend(published_logs.redaction(root))
        audited.extend(published_logs.driver_identifiers(root))
        causal_inputs = list(vectors(published_causal))
        snapshot_inputs = list(vectors(published_snapshot))
        snapshot_errors = list(vectors(published_snapshot_errors))
        audited.extend(published_implicit.extract(root))
        commit_programs = list(vectors(published_commits))
        transaction_writes = list(vectors(published_txn_writes))
        concern_errors = list(vectors(published_concern_errors))
        retry_writes = list(vectors(published_retry_writes))
        retry_batches = list(vectors(published_retry_writes, extractor="extract_batches"))
        retry_client_bulk = list(vectors(published_retry_bulk))
        overload = list(vectors(published_overload))
        overload_txn = list(vectors(published_overload_txn))
        pinning = list(vectors(published_pinning))
        pin_statements = list(vectors(published_pin_statements))
        watch_programs = list(vectors(published_watches))
        watch_failures = list(vectors(published_watches, extractor="errors"))
        watch_scope = list(vectors(published_watch_scope))
        watch_resume = list(vectors(published_watch_scope, extractor="resumes"))
        watch_changes = list(vectors(published_watch_changes))
        watch_catalog = list(vectors(published_watch_changes, extractor="catalog"))
        concern_catalog = list(vectors(published_concern_errors, extractor="catalog_examples"))
        concern_files = list(vectors(published_concern_errors, extractor="file_examples"))
        audited.extend(published_txn_faults.extract(root))
        audited.extend(published_monitor.visibility(root))
        audited.append(published_monitor.concern(root))
        audited.extend(published_monitor.identical_suites(root, tuple(audited)))
        audited.append(published_monitor.metadata(root))
        management = root / "src/libmongoc/tests/json/collection-management"
        clustered = list(clustered_rows((management / "clustered-indexes.json").read_text()))
        series = list(time_series_rows((management / "timeseries-collection.json").read_text()))
        audited.extend(published_management.extract(management, clustered, series))
        search = list(search_index_rows(root))
        audited.extend(published_search.link(search))
        audited.extend(published_grid_ids.extract(root, docs))
        audited.extend(published_grid_retries.extract(root))
        audited.extend(published_api.helper_cases(root))
        bulk_error_inputs = list(vectors(published_bulk_failures))
        read_inputs = list(vectors(published_reads))
        key_inputs = list(vectors(published_keys))
        hint_inputs = list(vectors(published_hints))
        output_inputs = list(vectors(published_output))
        update_inputs = list(vectors(published_updates))
        runner_crud = []
        for row, result in published_runner_crud.extract(root, update_inputs, read_inputs):
            if row is not None:
                runner_crud.append(row)
            audited.append(result)
        merge_inputs = list(vectors(published_responses))
        sites = []
        unified_rows = list(unified.extract(root, docs, audited, sites=sites))
        import runner_skips
        skips = runner_skips.extract(root, unified_rows)
        runner_skips.summarize(unified_rows, skips)
        import obligations
        obligations.summarize(unified_rows, sites)
        import conditional
        conditional_cases = list(conditional.models(qe_inputs, vault_inputs, root))
        conditional.summarize(unified_rows, sites, conditional_cases, qe_inputs, vault_inputs)
        import published_uri
        import public_suffix_cases
        import published_dns
        import handshake_tables
        import plain_cases
        import timeout_cases
        import vault_cases
        import oidc_cases
        import trace_cases
        import socks_cases
        import generic_cases
        import dbref_cases
        import uuid_cases
        import extended_cases
        import selection_cases
        import discovery_cases
        import discovery_integration
        vault_examples = vault_cases.fixtures(docs, root)
        import release_idl
        import distinct_fixtures
        import element_fixtures
        if (root / "VERSION_CURRENT").read_text().strip() != C_DRIVER["version"]:
            raise ValueError("libmongoc release file disagrees with the archive pin")
        entries = {"versions": [{"server": "8.0", "libmongoc": C_DRIVER["version"], "wire": wire}],
                   "source_lines": source_lines(docs, root, rules),
                   "inconsistencies": inconsistency_rows(docs),
                   "bson_tags": bson_tags(docs, root),
                   "gridfs": gridfs_rows(docs),
                   "gridfs_downloads": gridfs_downloads(docs),
                   "commands": commands, "syntax": syntax_rows(docs, commands), "operators": operators,
                   "declarations": release_idl.extract(docs, commands),
                   "depth_parameter": [release_idl.depth_parameter(docs)],
                   "references": operator_references(docs, operators),
                   "stable": stable_rows(docs),
                   "client": headers, "functions": functions,
                   "options": option_rows(root), "suites": case_rows(root),
                   "uri_cases": published_uri.extract(root),
                   "uri_disclosure": published_uri.disclosure(root),
                   "uri_typed": published_uri.typed_diagnostics(root),
                   "srv_hosts": published_uri.srv_hosts(root),
                   "suffix_examples": public_suffix_cases.extract(docs),
                   "dns_examples": published_dns.extract(root),
                   "dns_public": published_dns.service_examples(docs),
                   "handshake_providers": handshake_tables.providers(docs),
                   "handshake_agents": handshake_tables.agents(docs),
                   "handshake_updates": handshake_tables.updates(docs),
                   "plain_inputs": plain_cases.cases(docs),
                   "timeout_selection": timeout_cases.unavailable(docs),
                   "timeout_gridfs": timeout_cases.gridfs(docs),
                   "timeout_prose": timeout_cases.numbered(docs),
                   "vault_prose": vault_examples,
                   "encryption_prose": vault_cases.numbered(docs, vault_examples, qe_inputs),
                   "oidc_prose": oidc_cases.numbered(docs, root),
                   "trace_prose": trace_cases.numbered(docs),
                   "cmap_scripts": published_cmap.rows(docs),
                   "socks_prose": socks_cases.rows(docs),
                   "generic_commands": generic_cases.rows(docs),
                   "dbrefs": dbref_cases.cases(docs),
                   "uuid_vectors": uuid_cases.cases(docs),
                   "dbref_validation": dbref_cases.validations(root),
                   "extended_binary": extended_cases.examples(docs),
                   "selection_fixtures": selection_cases.rows(docs, root),
                   "discovery_fixtures": discovery_cases.rows(docs, root),
                   "discovery_integration": discovery_integration.rows(root, unified_rows),
                   "dns_polling": published_dns.polling(docs[published_dns.POLLING]),
                   "dns_zone": ({"owner": owner, "answers": records}
                                for owner, records in published_dns.zone(docs[published_dns.PROSE]).items()),
                   "uri_option_types": published_uri.option_types(root),
                   "examples": audited, "unified": unified_rows, "assertions": sites,
                   "runner_skips": skips,
                   "vault_keys": vault_inputs,
                   "qe_inputs": qe_inputs,
                   "conditional": conditional_cases,
                   "runner_crud": runner_crud,
                   "collection_batches": batch_inputs,
                   "bulk_failures": bulk_error_inputs,
                   "published_reads": read_inputs,
                   "stored_keys": key_inputs,
                   "silent_hints": hint_inputs,
                   "preferred_outputs": output_inputs,
                   "crud_programs": crud_inputs,
                   "crud_declarations": crud_types,
                   "crud_bindings": crud_bindings,
                   "crud_prose": crud_prose.extract(docs[crud_prose.PROSE], (root / crud_prose.TEST).read_text()),
                   "stream_prose": stream_prose.extract(docs[stream_prose.PROSE], (root / stream_prose.TEST).read_text()),
                   "session_prose": session_prose.extract(docs[session_prose.PROSE],
                                                          (root / session_prose.TEST).read_text(),
                                                          (root / session_prose.HEADER).read_text()),
                   "transaction_prose": transaction_prose.extract(docs, root),
                   "retry_prose": retry_prose.extract(docs, root),
                   "adaptive_prose": adaptive_prose.extract(docs, root),
                   "driver_scope": driver_scope.inventory(docs, ORIGINS["drivers"]),
                   "api_programs": api_inputs,
                   "api_transactions": api_transactions,
                   "monitored_reads": monitored,
                   "monitored_writes": monitored_writes,
                   "monitored_batches": monitored_batches,
                   "command_logs": command_logs,
                   "selection_logs": selection_logs,
                   "discovery_logs": discovery_logs,
                   "causal_programs": causal_inputs,
                   "snapshot_programs": snapshot_inputs,
                   "snapshot_errors": snapshot_errors,
                   "commit_programs": commit_programs,
                   "transaction_writes": transaction_writes,
                   "concern_errors": concern_errors,
                   "retry_writes": retry_writes,
                   "retry_batches": retry_batches,
                   "retry_client_bulk": retry_client_bulk,
                   "overload": overload,
                   "overload_txn": overload_txn,
                   "pinning": pinning,
                   "pin_statements": pin_statements,
                   "watch_programs": watch_programs,
                   "watch_failures": watch_failures,
                   "watch_scope": watch_scope,
                   "watch_resume": watch_resume,
                   "watch_changes": watch_changes,
                   "watch_catalog": watch_catalog,
                   "concern_catalog": concern_catalog,
                   "concern_files": concern_files,
                   "update_programs": update_inputs,
                   "merge_collision": merge_inputs,
                   "decimal": decimal_corpus.extract(root),
                   "search_indexes": search,
                   "time_series": series,
                   "clustered": clustered,
                   "clustered_dates": clustered_dates(docs),
                   "wildcard_products": wildcard_products(docs),
                   "storage_options": storage_examples(root),
                   "hashed_keys": hashed_examples(docs),
                   "script_averages": accumulator_examples(docs),
                   "split_events": split_examples(docs),
                   "oid_times": oid_examples(root), "derivative": derivative_examples(docs),
                   "bson_time": bson_time_declarations(root),
                   "distinct_cases": distinct_fixtures.extract(docs),
                   "element_cases": element_fixtures.extract(docs),
                   "bson_vectors": vector_cases.extract(root),
                   "bson_vector_api": vector_declarations(root),
                   "bson_prose_api": bson_api.declarations(root, bson_api.PROSE),
                   "bson_corpus_api": bson_api.declarations(root, corpus_cases.DECLARATIONS),
                   "bson_corpus": corpus_cases.extract(root),
                   "scores": score_examples(docs), "schema": schema_rows(docs)}
        output = {key: "".join(json.dumps(row, ensure_ascii=False) + "\n" for row in records)
                  for key, records in entries.items()}
        for key, data in output.items():
            path = SPEC / "inventory" / f"{key}.jsonl"
            if write:
                path.parent.mkdir(exist_ok=True)
                path.write_text(data)
            elif not path.is_file() or path.read_text() != data:
                raise ValueError(f"regeneration differs for {path.name}")
            print(f"{key} {len(data.splitlines())}")
        verify_inventory(write)
        print(f"verified {len(files)} documents and libmongoc {C_DRIVER['version']}")


def verify_inventory(write=False):
    paths = [SPEC / "origins.json", SPEC / "sources.sha256", *sorted((SPEC / "inventory").glob("*.jsonl"))]
    data = "".join(f"{digest(p.read_bytes())}  {p.relative_to(SPEC)}\n" for p in paths)
    lock = SPEC / "inventory.sha256"
    if write:
        lock.write_text(data)
    elif lock.read_text() != data:
        raise ValueError("inventory or upstream pins changed, review and regenerate from sources")


def rows(kind):
    return [json.loads(row) for row in (SPEC / "inventory" / f"{kind}.jsonl").read_text().splitlines()]


def summary():
    import unified
    import obligations
    import runner_skips
    import conditional

    verify_inventory()
    files = manifest()
    commands = rows("commands")
    operators = rows("operators")
    suites = rows("suites")
    programs = rows("unified")
    fields = [key for c in commands for t in c["tables"] for key in t["rows"].values()]
    for entry in commands:
        if f"manual/reference/command/{entry['command']}.txt" not in files:
            raise ValueError(f"missing manual source for {entry['command']}")
    for entry in operators:
        if operator_path(entry["page"]) not in files:
            raise ValueError(f"missing operator source for {entry['page']}")
    refs = rows("references")
    indexed = {(row["role"], row["symbol"]) for row in refs}
    return {
        "lockedDocuments": len(files),
        "deployments": deployment_scope.summarize(commands),
        "commandPages": len(commands),
        "indexNames": sum(bool(c["index"]) for c in commands),
        "removed": [c["command"] for c in commands if c["removed"]],
        "fieldTableRows": len(fields),
        "syntaxInputs": sum(len(row["inputs"]) for row in rows("syntax")),
        "fieldTypeLabels": sum(len(t.get("types", {})) for c in commands for t in c["tables"]),
        "unclassifiedCells": fields.count(None),
        "operatorPages": len(operators),
        "operatorNotices": {op["page"]: op["notices"] for op in operators if op.get("notices")},
        "operatorDeclarations": sum(len(op["declarations"]) for op in operators),
        "operatorReferences": len(refs),
        "referencesWithoutDeclaration": [r["role"] + " " + r["symbol"] for r in refs if not r["page"]],
        "declarationsWithoutReference": sorted(role + " " + key for op in operators
                                               for role, key, _ in op["declarations"] if (role, key) not in indexed),
        "operatorPagesWithoutDeclaration": [op["page"] for op in operators if not op["declarations"]],
        "stableApiCommandRows": sum(e["role"] == "dbcommand" for e in rows("stable")),
        "stableApiExcludedStages": sum(not e["v1"] for e in rows("stable")),
        "installedHeaders": len(rows("client")),
        "installedDeclarations": len(rows("functions")),
        "publicFunctions": sum(len(h["exports"]) for h in rows("client") if h["via"] is not None),
        "parserKeys": sum(len(p["recognizedKeys"]) for p in rows("options")),
        "unifiedSuites": len(suites),
        "unifiedCases": unified.summarize(suites, programs),
        "runnerSkips": runner_skips.summarize(programs, rows("runner_skips")),
        "assertions": obligations.summarize(programs, rows("assertions")),
        "conditional": conditional.summarize(programs, rows("assertions"), rows("conditional"), rows("qe_inputs"),
                                             rows("vault_keys")),
        "upstreamCases": sum(s["tests"] for s in suites),
        "searchIndexExamples": len(rows("search_indexes")),
        "timeSeriesExamples": len(rows("time_series")),
        "clusteredExamples": len(rows("clustered")),
        "clusteredDateExamples": len(rows("clustered_dates")),
        "wildcardProductExamples": len(rows("wildcard_products")),
        "storageOptionPairs": len(rows("storage_options")),
        "hashedKeyExamples": len(rows("hashed_keys")),
        "scriptAverages": len(rows("script_averages")),
        "largeChangeExamples": len(rows("split_events")),
        "decimalValues": sum(s["valid"] for s in rows("decimal")),
        "decimalParseErrors": sum(s["parseErrors"] for s in rows("decimal")),
        "objectIdTimeExamples": len(rows("oid_times")),
        "bsonTimeFunctions": len(rows("bson_time")),
        "distinctExamples": len(rows("distinct_cases")),
        "elementProjections": len(rows("element_cases")),
        "bsonVectorCases": len(rows("bson_vectors")),
        "bsonVectorFunctions": len(rows("bson_vector_api")),
        "bsonProseFunctions": len(rows("bson_prose_api")),
        "bsonCorpusFunctions": len(rows("bson_corpus_api")),
        "bsonCorpusCases": len(rows("bson_corpus")),
        "bsonCorpusReleaseSkips": sum(bool(r["releaseSkip"]) for r in rows("bson_corpus")),
        "hourlyDerivativeExamples": len(rows("derivative")),
        "scoreExamples": len(rows("scores")),
        "auditedDriverExamples": sum(t["status"] == "checked" for t in rows("examples")),
    }
