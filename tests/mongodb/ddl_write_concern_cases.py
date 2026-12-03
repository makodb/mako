"""Collection/index command write concerns and resulting catalog state."""
from itertools import product
from bson import BSON, Decimal128, Int64
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command, canonical


def observe(rows, reference):
    pass


def ddl_write_concerns(addresses, client):
    expected = None
    concerns = [None, {}, 1, [], {'w': 0}, {'w': 1}, {'w': 2}, {'w': -1},
                {'w': 1.9}, {'w': Decimal128('1.4')}, {'w': True}, {'w': None},
                {'w': {}}, {'w': {'tag': 1}}, {'w': {'tag': True}},
                {'w': 'majority'}, {'w': 'custom'}, {'j': None}, {'j': True},
                {'j': 1}, {'fsync': 1}, {'j': True, 'fsync': True},
                {'w': 0, 'j': True}, {'w': 0, 'fsync': True}, {'wtimeout': -1},
                {'wtimeout': 1}, {'wtimeout': Int64(2147483648)},
                {'unknown': 1}, {'provenance': 'unknown'}, {'provenance': 'clientSupplied'}]
    codec = CodecOptions(document_class=RawBSONDocument)
    for address in reversed(addresses):
        actual, labels, captures = [], [], []
        with client(address) as connection:
            db = connection.ddl_write_concern
            for kind, concern, present in product(['create', 'drop', 'dropDatabase', 'renameCollection', 'createIndexes', 'dropIndexes'], range(len(concerns)), [False, True]):
                connection.drop_database(db.name)
                if present:
                    db.rows.insert_many([{'_id': 1, 'n': 1}, {'_id': 2, 'n': 2}])
                    db.rows.create_index('n', name='n_1')
                command = {
                    'create': {'create': 'rows'},
                    'drop': {'drop': 'rows'},
                    'dropDatabase': {'dropDatabase': 1},
                    'renameCollection': {'renameCollection': db.name + '.rows', 'to': db.name + '.moved'},
                    'createIndexes': {'createIndexes': 'rows', 'indexes': [{'key': {'m': 1}, 'name': 'm_1'}]},
                    'dropIndexes': {'dropIndexes': 'rows', 'index': 'n_1'},
                }[kind]
                command['writeConcern'] = concerns[concern]
                database = 'admin' if kind == 'renameCollection' else db.name
                reply = raw_command(address, database, command)
                collections = sorted(db.list_collection_names())
                stored = {name: [row.raw.hex() for row in db[name].with_options(codec_options=codec).find().sort('_id', 1)] for name in collections}
                indexes = {name: [dict(spec) for spec in db[name].list_indexes()] for name in collections}
                label = [kind, concern, present]
                captures.append({'case': label, 'database': database, 'command': BSON.encode(command).hex(),
                                 'reply': reply.raw.hex(), 'rows': stored, 'collections': collections,
                                 'indexes': {name: [BSON.encode(spec).hex() for spec in specs] for name, specs in indexes.items()}})
                actual.append([canonical(reply), stored, collections, indexes])
                labels.append(label)
            connection.drop_database(db.name)
        observe(captures, expected is None)
        compare(actual, expected, labels)
        expected = actual
    return len(actual)
