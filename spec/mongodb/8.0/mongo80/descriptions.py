"""Advertised 8.0 bounds and C discovery snapshots of one configured endpoint."""

from dataclasses import dataclass, replace

from . import replica, stable_client
from .client import Call, ClientHistory
from .terms import Bind, Contains, History, Kind, Number, OneOf, Ref, Step, ok, require
from .wire_compression import IDS


PROFILES = {"standalone": "Standalone", "replica": "RSPrimary", replica.ROUTER: "Mongos"}
ADDRESS = Ref("clientAddress", Kind.STRING)
IDENTITY = Ref("selectedId", Kind.POSITIVE)
APIS = {
    "select": "mongoc_client_select_server",
    "lookup": "mongoc_client_get_server_description",
    "handshake": "mongoc_client_get_handshake_description",
    "list": "mongoc_client_get_server_descriptions",
    "release": "mongoc_server_descriptions_destroy_all",
    **{name: "mongoc_server_description_" + name for name in (
        "new_copy", "destroy", "id", "host", "type", "last_update_time",
        "round_trip_time", "hello_response", "compressor_id")}
}


def select_id(*, write):
    """Select one endpoint and keep its id after releasing the description."""
    steps = []
    for method, rule, args, result in (
            ("select", "select", {"write": write}, {}),
            ("id", "lookup", {"from": "current"}, {"value": Bind(IDENTITY.name, IDENTITY.kind)}),
            ("destroy", "copy", {"from": "current"}, {})):
        request = {"api": APIS[method], **args}
        expect = Contains({"events": [], "success": True, **result}, ("error",))
        steps.append(Call(("client.describe_" + rule,), None, request, expect))
    return steps


def hello(profile, *, legacy=False, codec=None):
    require(profile in PROFILES, "one endpoint")
    fields = {"maxBsonObjectSize": Number(16 * 1024 * 1024, True),
              "maxMessageSizeBytes": Number(48_000_000, True),
              "maxWriteBatchSize": Number(100_000, True), "maxWireVersion": Number(25, True)}
    if profile == "replica":
        fields["setName"] = replica.SET_NAME
    if profile == replica.ROUTER:
        fields["msg"] = "isdbgrid"
    if codec:
        fields["compression"] = [codec]
    modern = ok(isWritablePrimary=True, **fields)
    if not legacy:
        return modern
    old = ok(ismaster=True, **fields)
    return OneOf((modern, replace(old, absent=(*old.absent, "isWritablePrimary"))))


def histories():
    for profile in PROFILES:
        step = Step(("wire.body", "wire.frame", "hello.capacity"),
                    {"hello": 1, "$db": "admin"}, hello(profile))
        yield History("capacity_" + profile, (step, step), profile)


@dataclass(frozen=True)
class View(ClientHistory):
    codec: str | None = None


def session(profile, modern):
    require(profile in PROFILES, "one endpoint")
    codec = "zlib" if modern else None
    steps = [stable_client.configure({"version": "1"})] if modern else []

    def add(action, rule, args=None, **values):
        request = {"api": APIS[action], **(args or {})}
        result = {"success": True, "events": [], **values}
        steps.append(Call(("client.describe_" + rule,), None, request,
                          Contains(result, ("error",))))

    def inventory(size):
        add("list", "inventory", count=size)
        if size:
            add("id", "lookup", {"from": "array"}, value=IDENTITY)
            add("new_copy", "copy", {"from": "array"})
        add("release", "inventory")

    def inspect(source, *, initial=False):
        src = {"from": source}
        identity = Bind(IDENTITY.name, IDENTITY.kind) if initial else IDENTITY
        add("id", "lookup", src, value=identity)
        add("host", "location", src, value=ADDRESS)
        add("type", "location", src, value=PROFILES[profile])
        add("compressor_id", "codec", src, value=Number(IDS.get(codec, -1), True))
        add("hello_response", "hello", src, value=hello(profile, legacy=not modern, codec=codec))
        for action in ("last_update_time", "round_trip_time"):
            value = (Bind if initial else Ref)(action, Kind.NONNEGATIVE)
            add(action, "times", src, value=value)

    # Invalid selection fails locally and must leave the client disconnected.
    invalid = {"api": APIS["select"], "write": True, "preferences": "secondary"}
    result = {"success": False, "events": [], "selectionError": True}
    steps.append(Call(("client.describe_select",), None, invalid, Contains(result)))
    inventory(0)
    add("select", "select", {"write": True})
    inspect("current", initial=True)
    add("new_copy", "copy", {"from": "current"})
    add("destroy", "copy", {"from": "current"})
    inspect("copy")
    add("destroy", "copy", {"from": "copy"})
    add("lookup", "lookup")
    add("id", "lookup", {"from": "current"}, value=IDENTITY)
    add("destroy", "copy", {"from": "current"})
    # The initial connection handshake and latest monitoring check
    # can differ. Check identity and capabilities on the new handle
    # without equating the two hello documents or their timing fields.
    add("handshake", "handshake")
    add("id", "lookup", {"from": "current"}, value=IDENTITY)
    add("host", "location", {"from": "current"}, value=ADDRESS)
    add("type", "location", {"from": "current"}, value=PROFILES[profile])
    add("hello_response", "hello", {"from": "current"}, value=hello(profile, legacy=not modern, codec=codec))
    add("destroy", "copy", {"from": "current"})
    inventory(1)
    add("id", "lookup", {"from": "copy"}, value=IDENTITY)
    add("type", "location", {"from": "copy"}, value=PROFILES[profile])
    add("destroy", "copy", {"from": "copy"})
    add("select", "select", {"write": False})
    add("id", "lookup", {"from": "current"}, value=IDENTITY)
    add("destroy", "copy", {"from": "current"})
    label = "api" if modern else "default"
    return View(f"driver-description-{profile}-{label}", tuple(steps), profile, codec=codec)


def clients():
    for profile in PROFILES:
        for modern in (False, True):
            yield session(profile, modern)
