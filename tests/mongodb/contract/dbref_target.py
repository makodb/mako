"""Read the original server bytes and the implicit driver model on separate paths."""

import bsoncodec
from mongo80.terms import Violation


def observe(port, req):
    from bson import BSON, DBRef
    from bson.codec_options import CodecOptions
    from bson.raw_bson import RawBSONDocument
    from helper_target import observer
    from pymongo import MongoClient
    from pymongo.errors import PyMongoError

    def items(document):
        return [[k, v] for k, v in document.items()]

    def encoded(value):
        return items(bsoncodec.decode(BSON.encode({"v": value}))["v"])

    source = dict(req["input"])
    raw = bsoncodec.encode({"_id": 1, "v": source})
    listener = observer()
    try:
        with MongoClient("127.0.0.1", port, directConnection=True, serverSelectionTimeoutMS=8000,
                         socketTimeoutMS=8000, event_listeners=[listener]) as client:
            collection = client[req["database"]][req["collection"]]
            original = collection.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            if not original.insert_one(RawBSONDocument(raw)).acknowledged:
                raise Violation("DBRef seed unacknowledged")
            stored = original.find_one({"_id": 1})
            if req.get("targetRows"):
                if not client[req["resolve"]]["coll0"].insert_many(req["targetRows"]).acknowledged:
                    raise Violation("DBRef target unacknowledged")
            listener.active = "resolve" in req
            observed = collection.find_one({"_id": 1})
            if stored is None or observed is None or "v" not in observed:
                raise Violation("missing document in DBRef readback")
            value = observed["v"]
            out = {"stored": items(bsoncodec.decode(stored.raw)["v"]), "sameBytes": stored.raw == raw,
                   "typed": isinstance(value, DBRef),
                   "encoded": encoded(value)}
            if isinstance(value, DBRef):
                out["exposed"] = encoded(value.as_doc())
                attrs = {"values": [value.collection, value.id, value.database]}
                out["attributes"] = bsoncodec.decode(BSON.encode(attrs))["values"]
            if req.get("construct"):
                # Decode a top-level document to get native values without implicit DBRef conversion.
                args = BSON(bsoncodec.encode(source)).decode()
                ref, identifier, db = args.pop("$ref"), args.pop("$id"), args.pop("$db", None)
                try:
                    made = DBRef(ref, identifier, db, **args)
                except TypeError:
                    out["constructorError"] = True
                else:
                    out["constructed"] = encoded(made)
            if "resolve" in req and isinstance(value, DBRef):
                try:
                    out["resolved"] = client[req["resolve"]].dereference(value)
                except ValueError:
                    out["databaseError"] = True
                finally:
                    listener.active = False
                out["events"] = listener.events
            return out
    except PyMongoError as error:
        raise Violation("DBRef insert or read failed") from error
