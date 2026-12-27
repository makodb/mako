"""Observe the driver's conversion API and the bytes returned by the server independently."""

import uuid

import bsoncodec
from mongo80.terms import Violation


def observe(port, req):
    from bson import BSON, Binary
    from bson.binary import UuidRepresentation
    from bson.codec_options import CodecOptions
    from bson.raw_bson import RawBSONDocument
    from pymongo import MongoClient
    from pymongo.errors import PyMongoError

    def describe(value):
        if isinstance(value, uuid.UUID):
            return {"uuid": value.hex}
        if isinstance(value, Binary):
            return bsoncodec.decode(BSON.encode({"v": value}))["v"]
        raise Violation("unexpected UUID result type")

    def convert(method, *args):
        try:
            value = method(*args)
        except ValueError:
            return {"error": True}
        return describe(value)

    setting = req["setting"]
    option = "" if setting == "default" else "?uuidRepresentation=" + setting
    try:
        with MongoClient(f"mongodb://127.0.0.1:{port}/" + option, directConnection=True,
                         serverSelectionTimeoutMS=8000, socketTimeoutMS=8000) as client:
            records = client[req["database"]][req["collection"]]
            raw = records.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            if "native" in req:
                native = uuid.UUID(req["native"])
                names = {"standard": "STANDARD", "pythonLegacy": "PYTHON_LEGACY", "javaLegacy": "JAVA_LEGACY",
                         "csharpLegacy": "CSHARP_LEGACY", "unspecified": "UNSPECIFIED"}
                args = () if setting == "default" else (getattr(UuidRepresentation, names[setting]),)
                out = {"encoded": convert(Binary.from_uuid, native, *args),
                       "decoded": {k: convert(Binary(v.data, v.subtype).as_uuid, *args)
                                   for k, v in req["inputs"].items()}}
                try:
                    result = records.insert_one({"_id": native})
                except ValueError:
                    out["serializationError"] = True
                else:
                    if not result.acknowledged:
                        raise Violation("UUID insert unacknowledged")
                    out["serializationError"] = False
                out["stored"] = [bsoncodec.decode(row.raw) for row in raw.find({})]
                return out

            pair = {k: Binary(v.data, v.subtype) for k, v in req["pair"].items()}
            if not records.insert_one({"_id": 1, **pair}).acknowledged:
                raise Violation("UUID pair unacknowledged")
            stored = raw.find_one({"_id": 1}, {"_id": 0})
            row = records.find_one({"_id": 1}, {"_id": 0})
            if row is None or stored is None:
                raise Violation("missing UUID pair")
            return {"stored": bsoncodec.decode(stored.raw), "decoded": {k: describe(v) for k, v in row.items()}}
    except PyMongoError as error:
        raise Violation("UUID server operation failed") from error
