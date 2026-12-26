"""Local libmongoc URI option types, transitions and owned copies."""

from .client import ClientHistory
from .terms import Long, require
from .uri_parser import PROFILE, call, getter


SUITE = "uri-settings"
DEFAULT = "mongodb://host.example.test/"
KINDS = ("int32", "int64", "bool", "utf8")
FALLBACK = {"int32": 17, "int64": Long(2**40), "bool": True, "utf8": "fallback"}


def program(name, *steps):
    return ClientHistory("uri_settings_" + name, steps, profile=PROFILE)


def new(text=DEFAULT):
    return call("uri_new", "construct", inputs={"uri": text}, warned=False)


def destroy():
    return call("uri_destroy", "dispose")


def types(rows):
    for row in (*rows, {"option": "unknownkey", "types": []}):
        name = row["option"]
        require(name.isascii() and name.islower() and not set(row["types"]) - set(KINDS),
                "URI option classification")
        mixed = "".join(c.upper() if i % 2 else c for i, c in enumerate(name))
        yield program("types_" + name, *(
            call("uri_option_is_" + k, "types", inputs={"option": spelling},
                 value=k in row["types"], warned=name == "canonicalizehostname" and k == "bool")
            for spelling in dict.fromkeys((name, name.upper(), mixed)) for k in KINDS))


def constructors():
    yield program("host_port",
                  call("uri_new_for_host_port", "construct", inputs={"host": "host.example.test", "port": 29000}),
                  getter("string", "construct", "mongodb://host.example.test:29000/"),
                  getter("hosts", "hosts", [{"host": "host.example.test", "port": 29000}]),
                  getter("srv_hostname", "srv", None), destroy())
    yield program("bad_scheme", call("uri_new", "construct", inputs={"uri": "invalid://example.test/"},
                                     success=False, warned=True))
    for name, arg, service in (("default", "", "mongodb"), ("custom", "?srvServiceName=custom", "custom")):
        yield program("srv_" + name, new("mongodb+srv://host.example.test/" + arg),
                      getter("srv_hostname", "srv", "host.example.test"),
                      getter("srv_service_name", "srv", service), destroy())
    for i, (encoded, decoded) in enumerate([
        ("", ""), ("a%2Fb%40c+%20", "a/b@c+ "), ("%252F", "%2F"), ("é%E7%8C%AB", "é猫"),
        ("%", None), ("x%a", None), ("%GG", None), ("ab%00cd", None), ("%FF", None), ("%CC", None),
    ]):
        yield program("unescape_" + str(i), call("uri_unescape", "unescape", inputs={"value": encoded},
                                                 success=decoded is not None, value=decoded, warned=decoded is None))


def has(key, present):
    return call("uri_has_option", "presence", inputs={"option": key}, value=present)


def read(kind, key, expected=None, warned=False):
    fallback = FALLBACK[kind]
    value = fallback if expected is None else Long(expected) if kind == "int64" else expected
    return call("uri_get_option_as_" + kind, "typed_read", inputs={"option": key, "fallback": fallback},
                value=value, warned=warned)


def write(kind, key, value, ok=True, warned=False, rule="typed_write"):
    return call("uri_set_option_as_" + kind, rule, success=ok, warned=warned,
                inputs={"option": key, "value": Long(value) if kind == "int64" else value})


def set_value(key, rule, value, ok=True, **observed):
    return call("uri_set_" + key, rule, inputs={"value": value}, success=ok, **observed)


def typed():
    yield program("missing", new(), has("unknownKey", False),
                  *(read(k, "unknownKey") for k in KINDS), destroy())
    yield program("wrong_type", new(), write("bool", "retryWrites", False), has("RETRYWRITES", True),
                  write("int32", "retryWrites", 8, False, True), write("utf8", "retryWrites", "no", False),
                  read("int32", "retryWrites"), read("int64", "retryWrites"), read("utf8", "retryWrites"),
                  read("bool", "retryWrites", False), write("bool", "replicaSet", False, False),
                  has("replicaSet", False), destroy())
    yield program("zero", new(), write("int32", "connectTimeoutMS", 18), read("int64", "CONNECTTIMEOUTMS", 18),
                  write("int32", "ConnectTimeoutMS", 0), has("connecttimeoutms", True),
                  read("int32", "connectTimeoutMS"), read("int64", "connectTimeoutMS"),
                  write("int64", "wTimeoutMS", 0), has("wtimeoutms", True),
                  read("int32", "wtimeoutms"), read("int64", "wtimeoutms"),
                  getter("options", "typed_write", {"connecttimeoutms": 0, "wtimeoutms": Long(0)}), destroy())
    limit = 2**31 - 1
    yield program("wide", new(), write("int32", "wTimeoutMS", limit),
                  getter("options", "typed_write", {"wtimeoutms": Long(limit)}),
                  read("int32", "wtimeoutms", limit), read("int64", "wtimeoutms", limit),
                  write("int64", "wtimeoutms", limit + 1), read("int32", "wTimeoutMS", warned=True),
                  read("int64", "wtimeoutms", limit + 1), destroy())
    yield program("narrow", new(), write("int64", "socketTimeoutMS", limit, warned=True),
                  write("int64", "socketTimeoutMS", limit + 1, False, True),
                  read("int32", "sockettimeoutms", limit),
                  getter("options", "typed_write", {"sockettimeoutms": limit}), destroy())
    for key, good, bad in (("heartbeatFrequencyMS", 500, 499), ("zlibCompressionLevel", -1, -2),
                           ("zlibCompressionLevel", 9, 10)):
        yield program("limit_" + key.lower() + ("_low" if bad < good else "_high"), new(),
                      write("int32", key, good, rule="numeric_limits"),
                      write("int32", key, bad, False, True, "numeric_limits"), read("int32", key, good), destroy())

    yield program("text", new(), write("utf8", "replicaSet", "first"), getter("replica_set", "dedicated", "first"),
                  write("utf8", "REPLICASET", ""), read("utf8", "replicaSet", ""), read("bool", "replicaSet"),
                  getter("string", "original", DEFAULT), destroy())
    for suffix, replacement in (("", ""), ("AllowInvalidCertificates", "AllowInvalidCertificates"),
                                ("AllowInvalidHostnames", "AllowInvalidHostnames"),
                                ("ClientCertificateKeyFile", "CertificateKeyFile"),
                                ("ClientCertificateKeyPassword", "CertificateKeyFilePassword"),
                                ("CertificateAuthorityFile", "CAFile")):
        old, canonical = "ssl" + suffix, "tls" + replacement
        kind = "bool" if suffix == "" or suffix.startswith("Allow") else "utf8"
        first, second = (True, False) if kind == "bool" else ("one", "two")
        yield program("alias_" + old.lower(), new(), write(kind, old, first),
                      has(old, False), has(canonical, True), read(kind, canonical, first),
                      write(kind, canonical, second), read(kind, old.upper(), second),
                      getter("options", "typed_write", {canonical.lower(): second}), destroy())


def dedicated():
    name = "é" * 64
    yield program("appname", new(), getter("appname", "appname", None),
                  set_value("appname", "appname", name), read("utf8", "appName", name),
                  set_value("appname", "appname", name + "a", False), getter("appname", "appname", name),
                  write("utf8", "appName", name + "a", False, rule="appname"), getter("appname", "appname", name),
                  write("utf8", "appName", "last"), getter("appname", "appname", "last"), destroy())
    mode = "server_monitoring_mode"
    yield program("mode", new(), getter(mode, "mode", "auto"),
                  set_value(mode, "mode", "stream"), read("utf8", "serverMonitoringMode", "stream"),
                  set_value(mode, "mode", "POLL", False), getter(mode, "mode", "stream"),
                  write("utf8", "serverMonitoringMode", "poll"), getter(mode, "mode", "poll"),
                  write("utf8", "serverMonitoringMode", "bad", False, rule="mode"), getter(mode, "mode", "poll"),
                  set_value(mode, "mode", "auto"), getter(mode, "mode", "auto"), destroy())
    yield program("compressors", new(),
                  set_value("compressors", "compressors", "zstd,unknown,zlib", warned=True),
                  getter("compressors", "compressors", ["zstd", "zlib"]),
                  set_value("compressors", "compressors", "snappy", warned=False),
                  getter("compressors", "compressors", ["snappy"]),
                  set_value("compressors", "compressors", ""), getter("compressors", "compressors", []),
                  set_value("compressors", "compressors", "zlib"),
                  set_value("compressors", "compressors", None), getter("compressors", "compressors", []),
                  destroy())
    for mechanism, no_db, db in (("PLAIN", "$external", "data"), ("SCRAM-SHA-256", "admin", "data"),
                                 ("MONGODB-X509", "$external", "$external")):
        yield program("source_" + mechanism.replace("-", "_").lower(), new(),
                      getter("auth_source", "identity", "admin"), set_value("auth_mechanism", "mechanism", mechanism),
                      getter("auth_source", "identity", no_db), set_value("database", "identity", "data"),
                      getter("auth_source", "identity", db), set_value("database", "identity", "bad.name", False),
                      getter("database", "identity", "data"), set_value("auth_source", "identity", "chosen"),
                      set_value("auth_source", "identity", "bad.name", False),
                      getter("auth_source", "identity", "chosen"), destroy())


def owned_copy():
    props = {"SERVICE_NAME": "test"}
    fields = {"username": "test-é", "password": "test-ß", "database": "data", "auth_source": "source",
              "auth_mechanism": "GSSAPI", "appname": "test"}
    return program(
        "owned_copy", new(),
        *(set_value(k, "clone", v) for k, v in fields.items()),
        set_value("mechanism_properties", "mechanism", {"SERVICE_REALM": "TEST"}),
        set_value("mechanism_properties", "mechanism", props),
        getter("mechanism_properties", "mechanism", {"service_name": "test"}),
        getter("auth_mechanism", "mechanism", "GSSAPI"), getter("auth_source", "mechanism", "source"),
        set_value("compressors", "clone", "zlib"), call("uri_copy", "clone"),
        *(set_value(k, "clone", "changed") for k in fields),
        set_value("mechanism_properties", "clone", {}), set_value("compressors", "clone", "zstd"),
        *(getter(k, "clone", "changed") for k in fields), getter("mechanism_properties", "clone", {}),
        getter("compressors", "clone", ["zstd"]), destroy(),
        *(getter(k, "clone", v) for k, v in fields.items()),
        getter("mechanism_properties", "clone", {"service_name": "test"}),
        getter("compressors", "clone", ["zlib"]), getter("string", "clone", DEFAULT),
        getter("hosts", "clone", [{"host": "host.example.test", "port": 27017}]), destroy())


def codecs():
    from .compression_ping import MIXED
    for label, names in (("none", []), ("other", ["snappy", "zstd"]), ("enabled", ["zlib"])):
        for level in (-1, 0, 1, 9):
            key = "zlibCompressionLevel"
            options = [f"{key}={level}"]
            if names:
                options.append("compressors=" + ",".join(names))
            uri = DEFAULT + "?" + "&".join(options)
            yield program(f"level_{label}_{level}",
                          call("uri_new", "level", inputs={"uri": uri, "inspectDiagnostics": True},
                               warned=False, diagnostics=[]),
                          getter("compressors", "level", names),
                          getter("options", "level", {"zlibcompressionlevel": level}),
                          call("uri_get_option_as_int32", "level", inputs={"option": key, "fallback": 17},
                               value=level if level else 17, warned=False), destroy())
    warning = {"level": "warning", "text": 'Unsupported compressor in URI option "compressors"'}
    supported = {"snappy", "zlib", "zstd"}
    for offer in (*MIXED, "snappy,zstd,zlib"):
        entries = offer.split(",")
        names = [entry for entry in entries if entry in supported]
        count = len(entries) - len(names)
        uri = DEFAULT + "?compressors=" + offer
        yield program("warning_" + offer.replace(",", "_"),
                      call("uri_new", "codec_warning", inputs={"uri": uri, "inspectDiagnostics": True},
                           warned=bool(count), diagnostics=[warning] * count),
                      getter("compressors", "codec_warning", names), destroy())


def histories(rows):
    from .uri_names import names
    return (*types(rows), *constructors(), *typed(), *dedicated(), owned_copy(), *names(program, new, destroy),
            *codecs())
