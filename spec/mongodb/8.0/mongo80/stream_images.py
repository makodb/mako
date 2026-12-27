"""Collection settings at write time govern availability on the watch."""

from .streams import WIRE, Images, Stream, empty_batch
from .terms import OneOf, Step, fail, ok, require


class ImageStream(Stream):
    def __init__(self, name, images, *, capture=False):
        super().__init__("images_" + name, database="catalog_images_" + name, images=images, capture=capture)
        if capture:
            self.inspect()

    def inspect(self):
        self.model.issue({"listCollections": 1, "filter": {"name": self.collection}, "nameOnly": False})

    def enable(self, value):
        self.model.issue({"collMod": self.collection, "changeStreamPreAndPostImages": {"enabled": value}})
        if value:
            self.inspect()

    def unavailable(self):
        # A delete unambiguously requires a pre-image. A field update could
        # legally be reported as a replacement with its own post-image.
        require(self.images.before == "required" and self.index + 1 == len(self.log)
                and self.log[self.index].operation == "delete"
                and not self.log[self.index].captured, "one delete without an image")
        req = self._request()
        self.model.steps.append(Step((*WIRE, "stream.await", "stream.missing_image"),
                                     req, fail(), pending=empty_batch(req)))
        # The image rules do not specify cursor retention after the error.
        req = {"killCursors": self.collection, "cursors": [self.handle], "$db": self.database}
        replies = OneOf((ok(cursorsKilled=[self.handle], cursorsNotFound=[], cursorsAlive=[], cursorsUnknown=[]),
                         ok(cursorsKilled=[], cursorsNotFound=[self.handle], cursorsAlive=[], cursorsUnknown=[])))
        self.model.steps.append(Step((*WIRE, "stream.cleanup"), req, replies))
        self.handle = None


def histories():
    for mode in ("required", "whenAvailable", "off"):
        selection = Images(mode, mode if mode != "off" else "default")
        m = ImageStream(mode, selection, capture=True)
        m.open()
        m.write("insert", 1, {"v": 3, "stable": "x" * 120})
        m.write("update", 1, {"$inc": {"v": 1}})
        m.write("update", 1, {"$inc": {"v": 3}})
        m.write("replace", 1, {"v": 12})
        m.write("delete", 1)
        while m.index < len(m.log):
            m.next()
        m.empty()
        m.close()
        yield m.finish()

    m = ImageStream("toggle", Images("whenAvailable", "whenAvailable"))
    m.write("insert", 1, {"v": 3, "fixed": "x" * 120})
    m.open()
    m.write("update", 1, {"$inc": {"v": 1}})
    m.enable(True)
    m.write("update", 1, {"$inc": {"v": 2}})
    m.enable(False)
    m.write("delete", 1)
    m.enable(True)
    while m.index < len(m.log):
        m.next()
    m.empty()
    m.close()
    yield m.finish()

    m = ImageStream("missing", Images(before="required"), capture=True)
    m.write("insert", 1, {"v": 10})
    m.open()
    m.enable(False)
    m.write("delete", 1)
    m.enable(True)
    m.unavailable()
    yield m.finish()
