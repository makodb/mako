"""Check physical BSON shapes in generated requests against release declarations."""

from enum import IntEnum

from . import numeric_order, terms as t
from .idl_callbacks import CALLBACKS
from .idl_shapes import PARSERS, PUBLIC_FLAGS


class Form(IntEnum):
    OUTSIDE = 0
    UNRESOLVED = 1
    IGNORED = 2
    CUSTOM = 3
    CHECKED = 4


TAGS = {bool: "bool", int: "int", float: "double", t.Long: "long", str: "string",
        t.RepeatedText: "string", t.FreshPassword: "string", t.CollectionOf: "string",
        t.ConfigVersion: "int", dict: "object", list: "array", t.Binary: "bindata",
        t.ObjectId: "objectid", t.Millis: "date", t.Timestamp: "timestamp", t.PendingSnapshot: "timestamp",
        t.Decimal128: "decimal", type(None): "null", t.Undefined: "undefined", t.Regex: "regex",
        t.DBPointer: "dbPointer", t.Symbol: "symbol", t.Code: "javascript", t.BsonLimit: "limit"}
KINDS = {t.Kind.STRING: "string", t.Kind.NONEMPTY: "string", t.Kind.LOOPBACK_CLIENT: "string",
         t.Kind.BOOLEAN: "bool", t.Kind.LOGICAL_TIME: "timestamp", t.Kind.WALL_TIME: "date",
         t.Kind.OBJECT_ID: "objectid", t.Kind.DOCUMENT: "object", t.Kind.TOKEN: "object",
         t.Kind.BINARY: "bindata", t.Kind.UUID: "bindata", t.Kind.UUID4: "bindata", t.Kind.HEX: "string",
         t.Kind.LIVE_CURSOR: "long", t.Kind.COUNTER: "long", t.Kind.INT64: "long",
         t.Kind.POSITIVE_INT64: "long"}


def reference_kind(ref, scope):
    """Use only a documented input or a binding from an earlier observation."""
    kind = ref.kind if ref.kind is not None else scope.get(ref.name)
    if isinstance(kind, t.TimeFloor):
        return t.Kind.LOGICAL_TIME
    if isinstance(kind, t.NamespaceIn):
        return t.Kind.STRING
    if isinstance(kind, t.OneOf) and kind.choices and all(
            type(branch) in (dict, t.Contains) for branch in kind.choices):
        return t.Kind.DOCUMENT
    if type(kind) is t.DifferentFrom:
        return kind.previous.kind
    return kind if type(kind) is t.Kind else None


def tag(value, scope):
    if type(value) is t.Ref:
        return KINDS.get(reference_kind(value, scope))
    return TAGS.get(type(value))


def matches(expr, value, types, scope):
    if type(expr) is dict:
        if "array" in expr:
            if type(value) is not list:
                return Form.OUTSIDE
            return min((matches(expr["array"], v, types, scope) for v in value), default=Form.CHECKED)
        if "variant" in expr:
            return max(matches(branch, value, types, scope) for branch in expr["variant"])
        raise ValueError("unknown release shape")
    decl = types[expr]
    key = tag(value, scope)
    if key == "int" and type(value) is int and not -(2**31) <= value < 2**31:
        return Form.OUTSIDE
    if key is None:
        return Form.UNRESOLVED
    if decl["kind"] == "structs":
        return Form.CHECKED if key == "object" else Form.OUTSIDE
    if decl["kind"] == "enums":
        if key != decl["type"]:
            return Form.OUTSIDE
        if type(value) is t.Ref:
            return Form.UNRESOLVED
        return Form.CHECKED if value in decl["values"] else Form.OUTSIDE
    if "any" in decl["bson"]:
        if parser := PARSERS.get(expr):
            accepted = parser.accepts(key, value)
            if accepted is not None:
                return Form.CHECKED if accepted else Form.OUTSIDE
        if expr == "shard_version":
            # The release names an object. Keep older representations
            # custom. The generic binary case is a distinct BSON type.
            if key == "object":
                return Form.CHECKED
            if key == "bindata":
                return Form.OUTSIDE
        if expr == "object_owned_nonempty_serialize":
            # The find declaration accepts a document and ignores a
            # null. Its serializer also omits an empty object.
            if key == "object":
                return Form.CHECKED
            if key == "null":
                return Form.IGNORED
            if key in ("string", "bindata"):
                return Form.OUTSIDE
        return Form.CUSTOM
    if key not in decl["bson"]:
        return Form.OUTSIDE
    if subtype := decl.get("bindata_subtype"):
        if subtype not in ("uuid", "generic"):
            raise ValueError("unknown binary subtype")
        if type(value) is t.Ref:
            kind = reference_kind(value, scope)
            correct = kind in ((t.Kind.UUID, t.Kind.UUID4) if subtype == "uuid" else (t.Kind.BINARY,))
        else:
            correct = (t.Kind.UUID if subtype == "uuid" else t.Kind.BINARY).accepts(value)
        if not correct:
            return Form.OUTSIDE
    return Form.CHECKED


def domain(field, value, types, scope):
    if field.get("ignore"):
        return Form.IGNORED
    result = matches(field["type"], value, types, scope)
    # The public flags use the strict Boolean argument grammar. Numeric
    # coercion belongs to safeBool. Keep unnamed optional inputs separate.
    if (result is Form.CUSTOM and field["type"] == "optionalBool" and field.get("name") in PUBLIC_FLAGS
            and tag(value, scope) in ("int", "long", "double", "decimal")):
        return Form.OUTSIDE
    if result < Form.CUSTOM:
        return result
    for name, arg in field.get("validator", {}).items():
        if name == "callback":
            constraint = CALLBACKS.get(arg)
            checked = constraint.check(value, scope, field.get("name", "")) if constraint else None
            if checked is False:
                return Form.OUTSIDE
            if checked is None:
                result = Form.CUSTOM
            continue
        if type(value) not in numeric_order.TYPES:
            return Form.UNRESOLVED
        bound = float(arg) if "." in arg else int(arg)
        if type(value) in (float, t.Decimal128):
            ordered, exact = numeric_order.key(value)
            if not ordered or not exact.is_finite():
                return Form.OUTSIDE
        if not numeric_order.bounds("$" + name, value, bound):
            return Form.OUTSIDE
    return result
