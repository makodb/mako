"""DDL on a second collection under an ordinary database watch."""

from .model import Model
from .stream_catalog import CatalogWatch
from .terms import Contains, IfPresent, require


class Expanded(CatalogWatch):
    def __init__(self, expanded):
        super().__init__("expanded_" + str(expanded), scope="database",
                         database="catalog_ddl_" + str(expanded), expanded=expanded)
        self.target = Model("ddl", "watched", self.model.database)
        self.source_ns = Contains({"db": self.target.database, "coll": self.target.collection})

    def issue(self, command):
        require(self.handle is not None, "open the database watch before DDL")
        self.target.issue(command)
        self.model.steps.append(self.target.steps.pop())

    def describe(self):
        self.issue({"listCollections": 1, "filter": {"name": self.target.collection}, "nameOnly": False})

    def notice(self, name, description, **details):
        if self.expanded:
            uid = self.target.state.catalog.identity
            require(uid, "bind a collection identity first")
            self._notice(name, "stream." + name.lower(), ns=self.source_ns, collectionUUID=uid,
                         operationDescription=Contains(description), **details)

    def create(self):
        self.issue({"create": self.target.collection})
        self.describe()
        primary = self.target.state.catalog.indexes["_id_"]
        self.notice("create", {"idIndex": Contains(primary)}, nsType=IfPresent("collection"))

    def indexes(self):
        collection = self.target.collection
        spec = {"key": {"age": 1}, "name": "age_1"}
        self.issue({"createIndexes": collection, "indexes": [spec]})
        self.notice("createIndexes", {"indexes": [Contains(spec)]})
        for hidden in (True, False):
            old = self.target.state.catalog.indexes[spec["name"]].get("hidden", False)
            index = {"name": spec["name"], "hidden": hidden}
            self.issue({"collMod": collection, "index": index})
            self.notice("modify", {"index": Contains(index)}, stateBeforeChange=Contains({
                "collectionOptions": Contains({"uuid": self.target.state.catalog.identity}),
                "indexOptions": Contains({"hidden": old})}))
        self.issue({"dropIndexes": collection, "index": spec["name"]})
        self.notice("dropIndexes", {"indexes": [Contains(spec)]})
        self.describe()

    def drop(self):
        uid = self.target.state.catalog.identity
        self.issue({"drop": self.target.collection})
        if self.expanded:
            self._notice("drop", "stream.expanded_drop", ns=self.source_ns, collectionUUID=uid,
                         absent=("operationDescription",))
        else:
            self._notice("drop", "stream.normal_drop", ns=self.source_ns,
                         absent=("operationDescription", "collectionUUID"))


def histories():
    for enabled in (True, False, None):
        stream = Expanded(enabled)
        stream.open()
        stream.create()
        stream.indexes()
        stream.drop()
        stream.create()
        stream.drop()
        stream.empty()
        stream.close()
        yield stream.finish()
