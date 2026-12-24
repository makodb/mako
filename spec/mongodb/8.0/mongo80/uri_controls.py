"""Independent handle controls for the C release's URI parser restrictions."""

from . import uri_parser, uri_release
from .client import ClientHistory
from .terms import require


SUITE = "uri-controls"
PREFIX = "uri_control_"
CANONICAL = "CANONICALIZE_HOST_NAME"
MODES = {"readPreferenceTags": "secondary", "maxStalenessSeconds": "primaryPreferred"}
# Each value comes from the positive fixtures in the same driver release.
VALUES = {
    "zlibCompressionLevel": 9, "journal": False, "wTimeoutMS": 30000, "retryWrites": True,
    "connectTimeoutMS": 20000, "heartbeatFrequencyMS": 5000, "localThresholdMS": 3000,
    "serverSelectionTimeoutMS": 15000, "socketTimeoutMS": 7500, "directConnection": True,
    "maxStalenessSeconds": 120, "readPreferenceTags": [{"dc": "ny"}],
    "serverMonitoringMode": "auto", "serverSelectionTryOnce": False, "srvMaxHosts": 2,
    "tlsAllowInvalidCertificates": True, "tlsAllowInvalidHostnames": True, "tlsInsecure": True,
}


def selects(row):
    if row["skip"] or not row["exceptions"] or not row["valid"]:
        return False
    # The syntactic condition is decided before any driver is run.
    return not uri_release.release_case(row).steps[0].expect.fields["success"]


def canonical(row):
    parent, key = next((parent, k) for parent in ("options", "credential") for k in (row.get(parent) or {})
                       if k.lower().replace("_", "") in ("authmechanismproperties", "mechanismproperties"))
    group = row[parent]
    properties = group[key]
    original = properties[CANONICAL]
    require(original in ("none", "forward", "forwardAndReverse"), "known extended spelling")
    # These are controls for the parser. No assertion of equivalent
    # authentication behavior follows from changing an option value.
    token = "false" if original == "none" else "true"
    pattern = CANONICAL + ":" + original
    require(row["uri"].count(pattern) == 1, "unique canonicalization option")
    text = row["uri"].replace(pattern, CANONICAL + ":" + token)
    return {**row, "uri": text, parent: {**group, key: {**properties, CANONICAL: token}}}


def dotted(row):
    base, name = row["uri"].rsplit("/", 1)
    require(name == row["auth"]["db"] and name in ("admin.sock", "admin.shoe"), "dotted database")
    value = name.replace(".", "_")
    return {**row, "uri": base + "/" + value, "auth": {**row["auth"], "db": value}}


def scalar(row):
    base, query = row["uri"].split("?")
    head, sep, pair = query.rpartition("&")
    option, bad = pair.split("=")
    require(option in VALUES and bad in ("invalid", "foo", "-2", "-1", "10"), "malformed option")
    value = VALUES[option]
    prefix = head + sep
    settings = {option: value}
    if option in MODES:
        prefix = "readPreference=" + MODES[option] + "&"
    if option == "zlibCompressionLevel":
        require(head == "compressors=zlib", "retain compressor")
        settings["compressors"] = ["zlib"]
    else:
        require(not head, "one URI option")
    token = "dc:ny" if option == "readPreferenceTags" else str(value).lower()
    modified = base + "?" + prefix + option + "="
    return {**row, "uri": modified + token, "options": settings}, modified + bad


def controls(row):
    require(selects(row), "URI does not lack a handle under the release requirements")
    name = PREFIX + uri_parser.program(row).name.removeprefix(uri_parser.PREFIX)
    kind, = row["exceptions"]
    rule = "control_" + kind
    if kind == "canonical":
        valid = canonical(row)
    elif kind == "dotted":
        valid = dotted(row)
    else:
        require(kind == "eager", "known parser restriction")
        valid, with_mode = scalar(row)
        if with_mode != row["uri"]:
            # The positive peer needs a non-primary mode. Require the
            # original failure with this mode too, changing one field last.
            invalid = uri_parser.call("uri_new_with_error", "control_context", inputs={"uri": with_mode},
                                      success=False, hasError=True, invalidArgument=True,
                                      warned="readPreferenceTags=" in with_mode)
            yield ClientHistory(name + "_context", (invalid,), profile=uri_parser.PROFILE)
    repaired = {**valid, "exceptions": [], "warning": False}
    _, *getters, destroy = uri_parser.program(repaired).steps
    first = uri_parser.call("uri_new_with_error", rule, inputs={"uri": valid["uri"]}, hasError=False, warned=False)
    if kind == "dotted":
        getters.append(uri_parser.getter("database", rule, valid["auth"]["db"]))
    yield ClientHistory(name, (first, *getters, destroy), profile=uri_parser.PROFILE)


def histories(rows):
    return tuple(plan for row in rows if selects(row) for plan in controls(row))
