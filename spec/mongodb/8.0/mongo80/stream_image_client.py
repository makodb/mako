"""Image selection in the libmongoc unified change stream examples."""

from .catalog import Catalog
from .stream_client import WatchClient
from .streams import Change, Images, event
from .terms import Kind, fail, require


def image_plan(field, mode, enabled):
    require(field in ("fullDocument", "fullDocumentBeforeChange"), "one image option")
    selection = Images(before=mode) if field == "fullDocumentBeforeChange" else Images(after=mode)
    selection.stage(False)
    require(type(enabled) is bool and mode is not None and mode != "default", "explicit image scenario")
    c = WatchClient(f"image_{field}_{mode}_{enabled}", seed=1)
    config = {"collMod": c.collection, "changeStreamPreAndPostImages": {"enabled": enabled}}
    catalog = Catalog(exists=True)
    reply = catalog.transition(config, "contract", c.collection, c.data, set())
    c.call("write_command_with_opts", {"command": config}, ("client.write_command",), [config], reply=reply)
    c.watch(images=selection)
    before = dict(c.data[1])
    c.update({"_id": 1}, {"$set": {"x": 1}})
    if mode == "required" and not catalog.images:
        c.stream("change_stream_next", "client.image_error", success=False, absent=("event",),
                 commands=[c.continuation(c.cursor)])
        c.stream("change_stream_error_document", "client.image_status",
                 hasError=True, message=Kind.NONEMPTY, reply=fail())
        c.check_token()
    else:
        # This specific published example requires operationType update.
        # Other updates in the wire model still allow complete replacements.
        change = Change("update", 1, before, c.data[1], captured=catalog.images)
        ns = {"db": "contract", "coll": c.collection}
        delta, _ = event(change, ns, Kind.TOKEN, Kind.LOGICAL_TIME, images=selection).choices
        c.receive(delta, ("client.image_delta",))
    return c.finish()


def histories():
    for field in ("fullDocument", "fullDocumentBeforeChange"):
        for mode in ("whenAvailable", "required", "off"):
            if field == "fullDocument" and mode == "off":
                continue
            for enabled in (True, False):
                yield image_plan(field, mode, enabled)
