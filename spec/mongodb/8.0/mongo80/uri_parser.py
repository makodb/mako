"""Local-only connection string tests from three C driver registrations."""

from dataclasses import dataclass

from .client import Call, ClientHistory
from .terms import Bag, Contains, Number, require


SUITE = "uri-parser"
PROFILE = "driver-local"
PREFIX = "uri_"


@dataclass(frozen=True)
class Fixture(ClientHistory):
    source: str = ""
    first: int = 0
    last: int = 0
    index: int = 0


def call(api, rule, *, inputs=None, success=True, **output):
    return Call(("client.uri_" + rule,), None, {"api": "mongoc_" + api, **(inputs or {})},
                Contains({"success": success, "events": [], **output}, ("error",)))


def getter(key, rule, value):
    return call("uri_get_" + key, rule, value=value)


def properties(values):
    # The C API exposes mechanism properties as strings. A boolean
    # CANONICALIZE_HOST_NAME in the legacy suite is encoded in lower case.
    return Contains({k.lower(): str(v).lower() if type(v) is bool else v for k, v in values.items()})


def credentials(row):
    for group in ("auth", "credential"):
        for name, value in (row.get(group) or {}).items():
            if value is None:
                continue
            if name == "mechanism_properties":
                yield getter(name, "properties", properties(value))
            else:
                require(name in ("db", "source", "username", "password", "mechanism"), "credential getter")
                key = {"db": "auth_source", "source": "auth_source", "mechanism": "auth_mechanism"}.get(name, name)
                yield getter(key, "credential", value)


def options(values):
    regular, auth = {}, {}
    for name, value in values.items():
        key = name.lower()
        if key == "readconcernlevel":
            yield call("uri_get_read_concern", "read_concern")
            yield call("read_concern_get_level", "read_concern", value=value)
        elif key == "readpreferencetags":
            yield call("uri_get_read_prefs_t", "tags")
            yield call("read_prefs_get_tags", "tags", value=value)
        elif key == "compressors":
            yield getter("compressors", "algorithms", value)
        elif key == "authmechanismproperties":
            yield getter("mechanism_properties", "properties", properties(value))
            auth[key] = properties(value)
        elif key in ("authsource", "authmechanism"):
            auth[key] = value
        else:
            require(type(value) in (bool, int, str), "known scalar option")
            regular[key] = Number(value, True) if type(value) is int else value
            special = {"appname": "appname", "replicaset": "replica_set", "tls": "tls",
                       "servermonitoringmode": "server_monitoring_mode", "srvservicename": "srv_service_name"}
            if key in special:
                yield getter(special[key], "dedicated", value)
    if regular:
        yield getter("options", "options", Contains(regular))
    if auth:
        yield getter("credentials", "auth_options", Contains(auth))


def program(row):
    require(not row["skip"], "a C runner exclusion cannot be credited as a parser test")
    text, valid = row["uri"], row["valid"]
    require(type(text) is str and "\0" not in text and type(valid) is bool, "C string and expected validity")
    flags = {}
    if row.get("warning") is not None:
        require(type(row["warning"]) is bool, "expected warning flag")
        flags["warned"] = row["warning"]
    initial = call("uri_new_with_error", "parse", inputs={"uri": text}, success=valid, hasError=not valid, **flags)
    extra = tuple("client.uri_exception_" + k for k in row["exceptions"])
    calls = [Call(initial.rules + extra, None, initial.request, initial.expect)]
    if valid:
        calls.append(getter("string", "original", text))
        if row.get("hosts"):
            hosts = [{"host": entry["host"], "port": entry["port"] if entry["port"] is not None else 27017}
                     for entry in row["hosts"]]
            calls.append(getter("hosts", "hosts", Bag(hosts)))
        calls.extend(credentials(row))
        calls.extend(options(row.get("options") or {}))
        calls.append(call("uri_destroy", "dispose"))
    name = PREFIX + row["suite"].removesuffix(".json").replace("/", "_") + "_" + str(row["index"])
    return Fixture(name, tuple(calls), profile=PROFILE, source="src/libmongoc/tests/json/" + row["suite"],
                   first=row["first"], last=row["last"], index=row["index"])


def histories(rows):
    return tuple(program(row) for row in rows if not row["skip"])
