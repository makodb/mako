"""Extract public 8.0 command structure from pinned declarative interface files.

Only declarations selected by a manual command page or a referenced type
are published. Descriptions, compiler options and implementation bodies do
not participate. No YAML object constructor or upstream script runs here.
"""

from collections import defaultdict
import re


# These entry points use named request structures instead of IDL commands.
REQUESTS = {"applyOps": "ApplyOpsCommandInfoBase", "killSessions": "KillSessionsCmdFromClient",
            "killAllSessions": "KillAllSessionsCmd", "killAllSessionsByPattern": "KillAllSessionsByPatternCmd",
            "shardCollection": "ShardCollection"}
OPTIONS = {"getParameter": "GetParameterOptions"}
# The IDL explicitly names the public command in each response description.
# Do not attach similarly named replies for internal shard or config commands.
RESPONSES = {"analyzeShardKey": "analyzeShardKeyResponse", "configureQueryAnalyzer": "configureQueryAnalyzerResponse",
             "getDefaultRWConcern": "GetDefaultRWConcernResponse"}
GENERIC = ("GenericArguments", "GenericReplyFields")
FLAGS = ("optional", "ignore", "always_serialize", "supports_doc_sequence", "forward_to_shards", "forward_from_shards")
KINDS = ("commands", "structs", "types", "enums")
IDENT = re.compile(r"[A-Za-z_][A-Za-z_0-9]*")


class Located(dict):
    def __init__(self):
        super().__init__()
        self.lines = {}


def parse(text):
    # IDL permits unquoted enum values like off. YAML 1.1 would silently
    # turn these into booleans. Keep the spelling of non-flag scalars.
    import yaml

    def read(node):
        if isinstance(node, yaml.ScalarNode):
            return node.value
        if isinstance(node, yaml.SequenceNode):
            return [read(child) for child in node.value]
        if not isinstance(node, yaml.MappingNode):
            raise ValueError("invalid IDL declaration")
        result = Located()
        for key, child in node.value:
            if not isinstance(key, yaml.ScalarNode) or key.value in result:
                raise ValueError("duplicate or compound IDL key")
            result[key.value] = read(child)
            result.lines[key.value] = key.start_mark.line + 1
        return result

    return read(yaml.compose(text, Loader=getattr(yaml, "CBaseLoader", yaml.BaseLoader)))


def flag(value):
    if value not in ("true", "false"):
        raise ValueError(f"invalid IDL boolean {value!r}")
    return value == "true"


def split_args(text):
    depth = start = 0
    for i, ch in enumerate(text):
        if ch == "<":
            depth += 1
        elif ch == ">":
            depth -= 1
        elif ch == "," and depth == 0:
            yield text[start:i].strip()
            start = i + 1
        if depth < 0:
            raise ValueError("malformed IDL type")
    if depth:
        raise ValueError("malformed IDL type")
    yield text[start:].strip()


def type_expr(raw):
    if isinstance(raw, dict):
        if set(raw) != {"variant"} or not isinstance(raw["variant"], list):
            raise ValueError("invalid IDL variant")
        args = raw["variant"]
    elif isinstance(raw, str) and raw.startswith("array<") and raw.endswith(">"):
        return {"array": type_expr(raw[6:-1])}
    elif isinstance(raw, str) and raw.startswith("variant<") and raw.endswith(">"):
        args = list(split_args(raw[8:-1]))
    elif isinstance(raw, str) and IDENT.fullmatch(raw):
        return raw
    else:
        raise ValueError(f"unknown IDL type {raw!r}")
    if len(args) < 2:
        raise ValueError("empty or singleton IDL variant")
    return {"variant": [type_expr(t) for t in args]}


def leaves(expr, suffix=""):
    if isinstance(expr, str):
        yield expr, suffix
    elif set(expr) == {"array"}:
        yield from leaves(expr["array"], suffix + "[]")
    elif set(expr) == {"variant"}:
        for branch in expr["variant"]:
            yield from leaves(branch, suffix)
    else:
        raise ValueError("invalid type reference")


def field_paths(row, types, prefix="", ancestry=(), private=False):
    """Follow references and anonymous chains. Keep repeated variant paths distinct."""
    for name in row["chains"]:
        if name in ancestry:
            raise ValueError("cyclic anonymous declaration")
        yield from field_paths(types[name], types, prefix, (*ancestry, name), private)
    for item in row["fields"]:
        path = prefix + item["name"]
        private_path = private or item.get("stability") == "internal" or item.get("ignore", False)
        yield path, {**item, "source": row["source"], "symbol": row["symbol"], "privatePath": private_path}
        for name, suffix in leaves(item["type"]):
            if types[name]["kind"] == "structs" and name not in ancestry:
                yield from field_paths(types[name], types, path + suffix + ".", (*ancestry, name), private_path)


def declarations(row, types):
    name = row["command"]
    if row["kind"] == "commands":
        yield from field_paths(row, types)
        if "argument" in row:
            for ref, suffix in leaves(row["argument"]):
                if types[ref]["kind"] == "structs":
                    yield from field_paths(types[ref], types, name + suffix + ".")
    elif row["kind"] in ("options", "request"):
        prefix = name + "." if row["kind"] == "options" else ""
        for path, item in field_paths(types[row["symbol"]], types, prefix):
            if path != name:
                yield path, item


def fields(data):
    for name, field in data.get("fields", {}).items():
        if isinstance(field, str):
            field = {"type": field}
        item = {"name": name, "line": data["fields"].lines[name], "type": type_expr(field["type"])}
        item.update({k: flag(field[k]) for k in FLAGS if k in field})
        for key in ("stability", "default", "validator"):
            if key in field:
                item[key] = field[key]
        unknown = field.keys() - set(FLAGS) - {"stability", "default", "validator", "description", "cpp_name",
                                                "type", "non_const_getter", "query_shape"}
        if unknown:
            raise ValueError(f"review additional IDL field properties for {name}: {sorted(unknown)}")
        if "validator" in field and set(field["validator"]) - {"lt", "gt", "lte", "gte", "callback"}:
            raise ValueError(f"review field validator for {name}")
        yield item


def structures(data):
    row = {"fields": list(fields(data)), "chains": list(data.get("chained_structs", {}))}
    if "strict" in data:
        row["strict"] = flag(data["strict"])
    if "cpp_validator_func" in data:
        row["customValidation"] = True
    return row


def depth_parameter(docs):
    """Read the startup parameter and only its four linked constant declarations."""
    path = "release/src/mongo/rpc/object_check.idl"
    doc = parse(docs[path])
    param = doc["server_parameters"]["maxBSONDepth"]
    header = "mongo/bson/bson_depth.h"
    if (header not in doc["global"]["cpp_includes"] or param["set_at"] != "startup" or
            param["cpp_varname"] != "BSONDepth::maxAllowableDepth" or param["validator"] != {
                "gte": {"expr": "BSONDepth::kBSONDepthParameterFloor"},
                "lte": {"expr": "BSONDepth::kBSONDepthParameterCeiling"}}):
        raise ValueError("review maxBSONDepth declaration")
    declarations = re.findall(r"^\s*static constexpr std::u?int32_t (k\w+) = ([^;\n]+);$",
                              docs["release/src/" + header], re.MULTILINE)
    limits = dict(declarations)
    if (len(declarations) != 4 or len(limits) != 4 or
            limits.get("kBSONDepthParameterFloor") != "kExtraSystemDepthLevels + 1"):
        raise ValueError("review BSON depth constants")
    reserved = int(limits["kExtraSystemDepthLevels"])
    return {"parameter": "maxBSONDepth", "setAt": param["set_at"],
            "default": int(limits["kDefaultMaxAllowableDepth"]), "reserve": reserved,
            "minimum": reserved + 1, "maximum": int(limits["kBSONDepthParameterCeiling"])}


def definitions(docs):
    result = defaultdict(list)
    for path, text in sorted(docs.items()):
        if not path.startswith("release/src/mongo/") or not path.endswith(".idl"):
            continue
        doc = parse(text)
        for kind in KINDS:
            for key, data in doc.get(kind, {}).items():
                name = data["command_name"] if kind == "commands" else key
                result[kind == "commands", name].append((path, doc[kind].lines[key], kind, key, data))
    return result


def extract(docs, commands):
    symbols = definitions(docs)
    records = {}

    def lookup(name, is_command=False):
        candidates = symbols[is_command, name]
        if len(candidates) != 1:
            raise ValueError(f"expected one declaration for {name}, got {len(candidates)}")
        path, line, kind, key, data = candidates[0]
        return {"source": path, "line": line, "kind": kind, "symbol": key}, data

    def include(name):
        if name in records:
            return
        row, data = lookup(name)
        records[name] = row
        if row["kind"] == "structs":
            row.update(structures(data))
            follow(row)
        elif row["kind"] == "enums":
            row.update(type=data["type"], values=list(data["values"].values()))
        else:
            bson = data["bson_serialization_type"]
            row["bson"] = bson if isinstance(bson, list) else [bson]
            for k in ("bindata_subtype", "default"):
                if k in data:
                    row[k] = data[k]

    def follow(row):
        for name in row["chains"]:
            include(name)
        for item in row["fields"]:
            for ref, _ in leaves(item["type"]):
                include(ref)

    for name in GENERIC:
        include(name)
    for page in commands:
        name = page["command"]
        row = {"command": name, "manual": page["line"]}
        if page.get("removed"):
            row.update(kind="removed", removed=page["removed"])
        elif symbols[True, name]:
            declaration, data = lookup(name, True)
            row.update(declaration, namespace=data["namespace"], apiVersion=data["api_version"], **structures(data))
            if ("type" in data) != (data["namespace"] == "type"):
                raise ValueError(f"invalid IDL command argument for {name}")
            if "type" in data:
                row["argument"] = type_expr(data["type"])
                for ref, _ in leaves(row["argument"]):
                    include(ref)
            if "command_alias" in data:
                row["alias"] = data["command_alias"]
            if "allow_global_collection_name" in data:
                row["global"] = flag(data["allow_global_collection_name"])
            if "reply_type" in data:
                row["reply"] = data["reply_type"]
            if name in RESPONSES:
                symbol = RESPONSES[name]
                if "reply" in row or name not in lookup(symbol)[1]["description"]:
                    raise ValueError(f"review reply identity for {name}")
                row.update(reply=symbol, namedResponse=True)
            if "reply" in row:
                include(row["reply"])
            follow(row)
        elif name in REQUESTS or name in OPTIONS:
            symbol = (REQUESTS | OPTIONS)[name]
            include(symbol)
            if name not in lookup(symbol)[1]["description"]:
                raise ValueError(f"review request identity for {name}")
            row.update(kind="request" if name in REQUESTS else "options", symbol=symbol,
                       source=records[symbol]["source"], line=records[symbol]["line"])
        else:
            row["kind"] = "manual"
        yield row
    yield from (records[key] for key in sorted(records))
