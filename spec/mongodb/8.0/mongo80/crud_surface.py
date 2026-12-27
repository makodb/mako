"""Finite CRUD input language for the pinned 8.0 driver examples."""

from .terms import Long, require

COLLECTION = "Collection"
CLIENT = "MongoClient"
PUBLIC = "available"
NEWER = "later server"
EXCLUDED = "excluded by method"
REJECT = "server error"
DEPRECATED = "deprecated"


def binding_key(receiver, method):
    return receiver + "." + method


def index(bindings):
    result = {binding_key(r["receiver"], r["operation"]): r for r in bindings}
    require(len(result) == len(bindings), "distinct receiver and method")
    return result


def scalar(kind, value):
    """Check the finite input representation. BSON widths belong to command predicates."""
    if kind in ("any", "BSON value", "Any"):
        return True  # The caller still checks BSON encodability.
    if kind in ("String", "string"):
        return type(value) is str
    if kind in ("Document", "WriteConcern"):
        return type(value) is dict
    if kind in ("(String | Document)", "Document | String"):
        return type(value) in (str, dict)
    if kind in ("Document[]", "Array<Document>", "Iterable<Document>", "(Document | Document[])"):
        if type(value) is dict and kind == "(Document | Document[])":
            return True
        return type(value) is list and all(type(v) is dict for v in value)
    if kind == "Boolean":
        return type(value) is bool
    if kind in ("Int32", "Int64"):
        size = 31 if kind == "Int32" else 63
        return type(value) in (int, Long) and -(1 << size) <= value < 1 << size
    if kind == "CursorType":
        return value in ("NON_TAILABLE", "TAILABLE", "TAILABLE_AWAIT")
    if kind == "ReturnDocument":
        return value in ("BEFORE", "AFTER")
    return False


def model(bindings, scope, entry):
    """Separate the client namespace from the write model's own fields."""
    require(type(entry) is dict and len(entry) == 1, "one tagged write model")
    name, = entry
    require(type(name) is str and type(entry[name]) is dict, "named write model")
    fields = dict(entry[name])
    if scope == CLIENT:
        ns = fields.pop("namespace", None)
        require(type(ns) is str and "." in ns and all(ns.split(".", 1)), "namespace and model pair")
    return operation(bindings, scope + ".WriteModel", name, fields)


def operation(bindings, receiver, method, arguments, *, rejecting=None):
    """Resolve a flat unified-test call using the declared positional and options types."""
    key = binding_key(receiver, method)
    require(key in bindings and type(arguments) is dict, "registered CRUD operation")
    binding = bindings[key]
    parameters = {p["name"]: p for p in binding["parameters"]}
    options = {p["name"]: p for p in binding["options"]}
    require(parameters.keys().isdisjoint(options) and parameters.keys() <= arguments.keys(),
            "all positional CRUD fields")
    require(arguments.keys() <= (parameters.keys() | options.keys()), "declared CRUD field")
    require(rejecting is None or rejecting in arguments and rejecting in options
            and options[rejecting]["state"] == REJECT, "a declared server rejection")
    fields = []
    nested = []
    for name, value in arguments.items():
        spec = parameters.get(name) or options[name]
        if name in options:
            require(name == rejecting or spec["state"] in (PUBLIC, DEPRECATED), "in-scope option for positive 8.0 call")
            fields.append(name)
        if spec["type"] in ("NamespaceWriteModelPair[]", "WriteModel[]"):
            require(receiver in (COLLECTION, CLIENT) and method == "bulkWrite"
                    and type(value) is list and value, "nonempty write model array")
            for entry in value:
                nested.extend(model(bindings, receiver, entry))
        else:
            if key == "Collection.insertMany" and name == "documents":
                require(type(value) is list and value, "nonempty document list")
            require(scalar(spec["type"], value), "CRUD argument type for " + key + "." + name)
    return [(key, sorted(fields)), *nested]


def final_call(bindings, case):
    """Only the operation under test. DDL setup steps have a separate grammar."""
    operation_input = case["steps"][-1]
    name = operation_input["name"]
    receiver = COLLECTION
    if name == "clientBulkWrite":
        receiver, name = CLIENT, "bulkWrite"
    return operation(bindings, receiver, name, operation_input["arguments"])
