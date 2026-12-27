"""The client, database and collection inherit settings at creation."""

from .client import Call, event
from .client_settings import Settings, local
from .placement import cursor
from .stable_client import annotate
from .terms import Contains, Number, ok, require


DB = "contract"
COLLECTION = "scoped"
KINDS = ("read_concern", "write_concern", "read_prefs")
OWNERS = ("client", "database", "collection")
DEFAULT = (None, -2, "primary")


def policy(api, *args):
    install = {"read_concern": "rc_handle", "write_concern": "wc_handle", "read_prefs": "prefs_mode"}
    kind, = [key for key in KINDS if api.startswith(key + "_")]
    return local(api, install[kind], *args)


def access(owner, method, *, slot=0, success=True, args=None, **output):
    require(owner in ("uri", *OWNERS), "known policy owner")
    rule = "scope_" + owner
    if owner == "uri" and method.startswith(("get_read_", "get_write_", "set_read_", "set_write_")):
        rule += "_options"
    if owner == "uri" and method.endswith("read_prefs"):
        method += "_t"
    if owner == "client" and method == "get_default_database":
        rule = "scope_uri"
    return local(f"{owner}_{method}", rule, {"owner": owner, **(args or {})},
                 slot=slot, success=success, **output)


def observe(owner, values, *, slot=0):
    return [access(owner, "get_" + kind, slot=slot, value=v) for kind, v in zip(KINDS, values, strict=True)]


def install(owner, values):
    """After each setter destroy its input and inspect the owner's copy."""
    read, write, mode = values
    require(type(read) is str and type(write) is int and 1 <= write <= 4 and type(mode) is str,
            "explicit owner settings")
    return [
        policy("read_concern_new"), policy("read_concern_set_level", {"value": read}),
        access(owner, "set_read_concern"), policy("read_concern_destroy"),
        policy("write_concern_new"), policy("write_concern_set_w", {"value": write}),
        access(owner, "set_write_concern"), policy("write_concern_destroy"),
        policy("read_prefs_new", {"mode": mode}), access(owner, "set_read_prefs"), policy("read_prefs_destroy"),
        *observe(owner, values),
    ]


def lifetime():
    first = ("local", 1, "secondaryPreferred")
    second = ("majority", 2, "nearest")
    third = ("available", 3, "primaryPreferred")
    fourth = ("snapshot", 4, "secondary")
    calls = [
        access("client", "get_default_database", found=False),
        local("client_get_uri", "uri_view"), local("uri_copy", "uri_view"),
        access("uri", "get_database", value=None),
        access("uri", "set_database", args={"name": DB}),
        access("uri", "set_database", args={"name": "ambiguous.db"}, success=False),
        access("uri", "get_database", value=DB),
        *observe("uri", DEFAULT), *install("uri", first),
        local("client_new_from_uri", "uri_create"),
        access("uri", "set_database", args={"name": "later"}),
        *install("uri", second), access("uri", "destroy"),
        *observe("client", first), access("client", "get_default_database", found=True),
        access("database", "get_name", value=DB),
        *install("client", second), *observe("database", first),
        access("database", "copy"), *install("database", third),
        access("database", "get_collection", args={"name": COLLECTION}),
        *install("database", fourth), access("database", "destroy"),
        access("database", "get_name", slot=1, value=DB),
        *observe("database", first, slot=1), access("database", "destroy", slot=1),
        *observe("collection", third), access("collection", "copy"),
        *install("collection", fourth), access("collection", "destroy"),
        access("collection", "get_name", slot=1, value=COLLECTION),
        *observe("collection", third, slot=1), access("collection", "destroy", slot=1),
        access("client", "get_collection", args={"database": DB, "name": COLLECTION}),
        *observe("collection", second), access("collection", "destroy"),
    ]
    return Settings("driver-settings-owners", tuple(calls))


def command(owner, slot, direction, body, options, defaults, result):
    read, write, _ = defaults
    fields, absent = {}, []
    for key, applies, default in (("readConcern", "read" in direction, {"level": read}),
                                  ("writeConcern", "write" in direction, {"w": write})):
        if applies:
            fields[key] = options.get(key, default)
        else:
            absent.append(key)
    req = {"api": f"mongoc_{owner}_{direction}_command_with_opts", "owner": owner,
           "settingsSlot": slot, "database": DB, "command": body, "opts": options}
    started = event({**body, **fields}, tuple(absent))
    expected = Contains({"success": True, "reply": result, "events": [started]}, ("error",))
    return annotate(Call(("client.scope_commands", "client.monitor"), next(iter(body)), req, expected), None)


def commands(owner):
    require(owner in OWNERS, "command owner")
    name = "inherited_" + owner
    output = "out_" + owner
    first, second = ("local", 1, "primary"), ("majority", 1, "primary")
    calls = install("client", first)
    if owner != "client":
        calls.append(access("client", "get_database", args={"name": DB}))
        calls.extend(install("client", second))
        if owner == "collection":
            calls.append(access("database", "get_collection", args={"name": name}))
            calls.extend(install("database", second))
            calls.append(access("database", "destroy"))
        calls.append(access(owner, "copy"))
        calls.extend(install(owner, second))
        calls.append(access(owner, "destroy"))
    slot = 0 if owner == "client" else 1
    calls.extend(observe(owner, first, slot=slot))
    rows = [{"_id": i, "v": owner} for i in (1, 2)]

    def issue(mode, body, result, opts=None):
        calls.append(command(owner, slot, mode, body, opts or {}, first, result))

    def read(collection, opts=None):
        issue("read", {"find": collection, "filter": {}, "sort": {"_id": 1}},
              cursor(rows, DB + "." + collection), opts)

    for i, row in enumerate(rows):
        issue("write", {"insert": name, "documents": [row], "ordered": True}, ok(n=Number(1, True)),
              {"writeConcern": {"w": "majority"}} if i else None)
    read(name)
    read(name, {"readConcern": {"level": "majority"}})
    for opts in ({}, {"readConcern": {"level": "majority"}}, {"writeConcern": {"w": "majority"}}):
        issue("read_write", {"aggregate": name, "pipeline": [{"$out": output}], "cursor": {}},
              cursor([]), opts)
        read(output)
    if owner != "client":
        calls.append(access(owner, "destroy", slot=slot))
    return Settings("driver-settings-" + owner, tuple(calls))


def histories():
    return [lifetime(), *(commands(owner) for owner in OWNERS)]
