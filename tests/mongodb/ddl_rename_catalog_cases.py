"""Rename diagnostics for missing databases, collections and retained catalogs."""
from itertools import product
from bson import BSON
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command, canonical


def observe(rows, reference):
    pass


def ddl_rename_catalog(addresses, client):
    expected = None
    codec = CodecOptions(document_class=RawBSONDocument)
    for address in reversed(addresses):
        actual, labels, captures = [], [], []
        with client(address) as connection:
            db = connection.ddl_rename_catalog
            for state, target, concern in product(range(5), ['moved', 'rows'], [{}, {'w': 2}]):
                connection.drop_database(db.name)
                if state == 1: db.keep.insert_one({'_id': 1})
                if state in [2, 3, 4]:
                    db.rows.insert_one({'_id': 1})
                    if state == 2: db.rows.drop()
                    if state == 3: connection.drop_database(db.name)
                    if state == 4: db.moved.insert_one({'_id': 2})
                command = {'renameCollection': db.name + '.rows', 'to': db.name + '.' + target, 'writeConcern': concern}
                reply = raw_command(address, 'admin', command)
                collections = sorted(db.list_collection_names())
                stored = {name: [row.raw.hex() for row in db[name].with_options(codec_options=codec).find().sort('_id', 1)] for name in collections}
                indexes = {name: [dict(spec) for spec in db[name].list_indexes()] for name in collections}
                label = [state, target, concern]
                captures.append({'case': label, 'database': 'admin', 'command': BSON.encode(command).hex(), 'reply': reply.raw.hex(), 'rows': stored, 'collections': collections, 'indexes': {name: [BSON.encode(spec).hex() for spec in specs] for name, specs in indexes.items()}})
                actual.append([canonical(reply), stored, collections, indexes]); labels.append(label)
            connection.drop_database(db.name)
        observe(captures, expected is None); compare(actual, expected, labels); expected = actual
    return len(actual)
