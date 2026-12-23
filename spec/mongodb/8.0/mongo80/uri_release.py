"""Parser-only 2.6.1 requirements independent of the cross-driver URI fixtures."""

from .terms import Contains, require
from .uri_parser import Fixture, PROFILE, call, getter, options

SUITE = "uri-release"
IGNORED = {"maxidletimems", "minpoolsize", "maxconnecting", "timeoutms",
           "proxyhost", "proxyusername", "proxypassword", "proxyport"}
NEGATIVE = {"connectTimeoutMS", "localThresholdMS", "serverSelectionTimeoutMS", "socketTimeoutMS"}


def release_case(row):
    text = row["uri"]
    require(chr(0) not in text and (row["skip"] or row["exceptions"]), "registered URI divergence or skipped input")
    keys = [item.split("=", 1)[0] for item in text.partition("?")[2].split("&")]
    ignored = {k.lower() for k in keys} & IGNORED
    values = {}
    after = []
    accepted = False
    if row["skip"]:
        if row["suite"] == "auth/legacy/connection-string.json":
            require(keys == ["authMechanism"] and text.endswith("=MONGODB-OIDC"), "OIDC parser-only input")
            rule = "release_oidc"
            values["warned"] = False
            after.extend([getter("auth_mechanism", rule, "MONGODB-OIDC"), getter("auth_source", rule, "$external")])
        else:
            require(ignored and row["suite"].startswith("uri-options/"), "unsupported URI option group")
            rule = "release_ignored"
            values["warned"] = True
            after.append(getter("options", rule, Contains({}, tuple(sorted(ignored)))))
            after.extend(options({k: v for k, v in (row.get("options") or {}).items() if k.lower() not in ignored}))
        accepted = True
    elif row["exceptions"] == ["dotted"]:
        rule = "release_dotted"
        values.update(invalidDatabase=True, warned=False)
    elif row["exceptions"] == ["canonical"]:
        rule = "release_canonical"
        values["warned"] = False
    elif row["exceptions"] == ["negative"]:
        key, = keys
        require(key in NEGATIVE and text.endswith("=-2"), "one known negative timeout")
        rule = "release_negative"
        accepted = True
        values["warned"] = False
        after.append(call("uri_get_option_as_int32", rule, inputs={"option": key, "fallback": 27}, value=-2))
        after.append(getter("options", rule, Contains({key.lower(): -2})))
    else:
        require(row["exceptions"] == ["eager"], "unknown C parser exception")
        rule = "release_eager"
        if keys in (["enableOverloadRetargeting"], ["maxIdleTimeMS"]):
            rule = "release_warning"
            values["warned"] = True
            after.append(getter("options", rule, Contains({}, (keys[0].lower(),))))
            accepted = True
        elif keys == ["readPreferenceTags"]:
            values["warned"] = True
    if not accepted:
        values["invalidArgument"] = True
    first = call("uri_new_with_error", rule, inputs={"uri": text}, success=accepted, hasError=not accepted, **values)
    calls = [first]
    if accepted:
        calls.extend([getter("string", "original", text), *after, call("uri_destroy", "dispose")])
    slug = row["suite"].removesuffix(".json").replace("/", "_") + "_" + str(row["index"])
    return Fixture("uri_release_" + slug, tuple(calls), profile=PROFILE, source="src/libmongoc/tests/json/" + row["suite"],
                   first=row["first"], last=row["last"], index=row["index"])


def histories(rows):
    return tuple(release_case(row) for row in rows if row["skip"] or row["exceptions"])
