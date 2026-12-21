"""Published collection creation and modification on isolated namespaces."""

from dataclasses import replace

from .catalog_client import CatalogClient
from .client import Call
from .terms import Contains, Kind, Number, require

MODIFY = "mongoc_database_write_command_with_opts"
CAPTURE = "changeStreamPreAndPostImages"
SEED = ({"_id": 1, "x": 1}, {"_id": 2, "x": 1})


def transition(client, command):
    return client.catalog.transition(command, "contract", client.collection, client.data, set())


def modify(client, options):
    command = {"collMod": client.collection, **options}
    reply = transition(client, command)
    success = reply.fields["ok"] == Number(1)
    rule = "client.collection_modify"
    result = {}
    if not success:
        require(reply.fields["code"] == Number(359, True) and reply.conflict_groups == ((1, 2),),
                "the published conversion has exactly one duplicate group")
        # This particular published errorResponse also fixes the order.
        groups = [Contains({"ids": list(group)}) for group in reply.conflict_groups]
        reply = replace(reply, fields={**reply.fields, "violations": groups})
        rule = "client.collection_violations"
        result["error"] = Contains({"domain": "server", "code": 359, "message": Kind.NONEMPTY})
    event = {"name": "collMod", "database": "contract", "command": Contains(command, ("collection",))}
    request = {"api": MODIFY, "database": "contract", "command": command}
    expected = {"events": [event], "success": success, "reply": reply, **result}
    client.calls.append(Call((rule, "client.monitor"), "collMod", request,
                             Contains(expected, ("error",) if success else ())))


def images(change):
    c = CatalogClient("images_modify" if change else "images_create")
    name = c.collection
    # Normalize the drop precondition to a known empty collection.
    for command in ({"create": name}, {"drop": name}):
        transition(c, command)
        if "create" in command:
            c.record("database_create_collection", "client.image_create", command, name=name)
        else:
            c.record("collection_drop_with_opts", "client.image_create", command)
    options = {CAPTURE: {"enabled": not change}}
    create = {"create": name, **options}
    transition(c, create)
    c.record("database_create_collection", "client.image_create", create, args={"opts": options}, name=name)
    query = {"filter": {"name": name}}
    c.record("database_has_collection", "client.collection_exists", {"listCollections": 1, **query},
             exists=c.catalog.exists, errorCode=0, errorDomain=0, errorMessage="")
    if change:
        modify(c, {CAPTURE: {"enabled": True}})
    require(c.catalog.images, "capture must be active after the last change")
    opts = {**query, "nameOnly": False}
    command = {"listCollections": 1, **opts}
    rows = transition(c, command).fields["cursor"].fields["firstBatch"]
    c.record("database_find_collections_with_opts", "client.image_catalog", command,
             args={"opts": opts}, rows=rows)
    return replace(c.finish(), profile="replica")


def conflict():
    c = CatalogClient("prepare_violations")
    c.insert(list(SEED), many=True)
    c.catalog.exists = True
    key = {"x": 1}
    c.create([{"keys": key}])
    modify(c, {"index": {"keyPattern": key, "prepareUnique": True}})
    c.insert([{"_id": 3, "x": 1}])
    modify(c, {"index": {"keyPattern": key, "unique": True}})
    require(list(c.data.values()) == list(SEED), "conversion must preserve both original documents")
    c.find({}, sort={"_id": 1})
    return c.finish()


def histories():
    return [images(False), images(True), conflict()]
