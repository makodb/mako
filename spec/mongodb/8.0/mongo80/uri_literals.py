"""The connection-string grammar as observed by an isolated C URI parser."""

from .terms import Contains, Long, TextIncludes
from .uri_constraints import BASE
from .uri_parser import call, getter
from .uri_prose import constructor
from .uri_settings import destroy, program


BOOLEANS = ((True, ("true", "1", "yes", "y", "t")), (False, ("false", "0", "-1", "no", "n", "f")))
EMPTY = ("retryReads", "connectTimeoutMS", "wtimeoutMS")


def encoded(value):
    return "".join(f"%{c:02X}" for c in value.encode("utf-8"))


def values():
    for expected, tokens in BOOLEANS:
        for i, text in enumerate(tokens):
            canonical = str(expected).lower()
            msg = None if i == 0 else TextIncludes(("Deprecated boolean value", "retryreads", "=" + canonical))
            for label, raw in (("plain", text), ("escaped", encoded(text))):
                rule = "legacy_boolean" if i else "standard_boolean"
                key = f"literal_{canonical}_{i}_{label}"
                start = constructor("uri_new_with_error", rule, BASE + "?retryReads=" + raw, warning=msg)
                yield program(key, start, getter("options", rule, Contains({"retryreads": expected})), destroy())
    for name in EMPTY:
        key = name.lower()
        message = TextIncludes(("Empty value provided", key))
        start = constructor("uri_new_with_error", "empty_typed", BASE + "?" + name + "=", warning=message)
        yield program("empty_" + key, start, getter("options", "empty_typed", Contains({}, (key,))), destroy())
    for key, number, expected in (("connectTimeoutMS", "1234", 1234),
                                  ("wtimeoutMS", "4294967296", Long(2**32))):
        for label, raw in (("plain", number), ("escaped", encoded(number))):
            start = constructor("uri_new_with_error", "literal_integer", BASE + "?" + key + "=" + raw)
            yield program("number_" + key.lower() + "_" + label, start,
                          getter("options", "literal_integer", Contains({key.lower(): expected})), destroy())


def properties():
    base = BASE + "?authMechanism=MONGODB-OIDC&authMechanismProperties=ENVIRONMENT:azure,TOKEN_RESOURCE:"
    # Parse a value containing more colons than the property delimiter.
    # Never instantiate a client or request a token.
    value = "mongodb://foo"
    for label, token in (("plain", value), ("escaped", encoded(value))):
        start = constructor("uri_new_with_error", "property_colons", base + token)
        props = {"environment": "azure", "token_resource": value}
        yield program("property_colons_" + label, start, getter("mechanism_properties", "property_colons", props),
                      destroy())


def userinfo():
    server = "@host.example.test/"
    for label, text in (("second_colon", "name:first:second"), ("second_at", "name:a@b"),
                        ("invalid_percent", "na%me"), ("lone_percent", "name:test%")):
        start = call("uri_new_with_error", "literal_rejection", success=False,
                     inputs={"uri": "mongodb://" + text + server, "inspectDiagnostics": True},
                     hasError=True, invalidArgument=True, message=TextIncludes(("encod",)))
        yield program("userinfo_" + label, start)
        if label == "second_at":
            # The 2.6.1 authority parser splits on the first separator
            # and checks only the first character of the remaining host.
            rule = "separator_261"
            accepted = constructor("uri_new_with_error", rule, start.request["uri"])
            hosts = [{"host": "b@host.example.test", "port": 27017}]
            yield program("userinfo_" + label + "_261", accepted, getter("hosts", rule, hosts), destroy())
    for label, value in (("at", "@"), ("colon", ":"), ("pct", "%"), ("plus", "+"), ("space", " ")):
        text = "mongodb://a" + encoded(value) + "b:c" + encoded(value) + "d" + server
        start = constructor("uri_new_with_error", "literal_credential", text)
        yield program("userinfo_" + label, start, getter("username", "literal_credential", "a" + value + "b"),
                      getter("password", "literal_credential", "c" + value + "d"), destroy())


def databases():
    for index, bad in enumerate(("/", "\\", " ", '"', "$")):
        text = BASE + "a" + encoded(bad) + "b"
        start = call("uri_new_with_error", "path_characters", success=False,
                     inputs={"uri": text}, hasError=True, invalidArgument=True, invalidDatabase=True)
        yield program(f"path_character_{index}", start)
    for name, value in (("ascii", "a_b"), ("utf8", "a猫b"), ("plus", "a+b")):
        start = constructor("uri_new_with_error", "path_name", BASE + encoded(value))
        yield program("path_name_" + name, start, getter("database", "path_name", value),
                      getter("username", "path_name", None), getter("password", "path_name", None),
                      getter("auth_mechanism", "path_name", None), destroy())


def histories():
    return [*values(), *properties(), *userinfo(), *databases()]
