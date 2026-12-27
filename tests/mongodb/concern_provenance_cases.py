"""Write concern provenance types, source admission and validation precedence."""
from itertools import product
from bson import BSON, Decimal128
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command, canonical


def observe(rows, reference):
    pass


def concern_provenance(addresses, client):
    expected = None
    values = [None, False, 1, 1.0, Decimal128('1'), [], {}, '', 'clientSupplied',
              'customDefault', 'getLastErrorDefaults', 'implicitDefault', 'internalWriteDefault',
              'unknown', 'clientSupplied\0x', 'λ']
    for address in reversed(addresses):
        actual, labels, captures = [], [], []
        with client(address) as connection:
            db = connection.concern_provenance
            def capture(label, kind, concern):
                connection.drop_database(db.name)
                db.rows.insert_one({'_id': 1, 'n': 1})
                commands = {
                    'insert': {'insert': 'rows', 'documents': [{'_id': 2, 'n': 2}]},
                    'update': {'update': 'rows', 'updates': [{'q': {'_id': 1}, 'u': {'$inc': {'n': 1}}}]},
                    'delete': {'delete': 'rows', 'deletes': [{'q': {'_id': 1}, 'limit': 1}]},
                    'findAndModify': {'findAndModify': 'rows', 'query': {'_id': 1}, 'update': {'$inc': {'n': 1}}, 'new': True},
                    'bulkWrite': {'bulkWrite': 1, 'ops': [{'update': 0, 'filter': {'_id': 1}, 'updateMods': {'$inc': {'n': 1}}}], 'nsInfo': [{'ns': db.name + '.rows'}], 'errorsOnly': False},
                }
                command = {**commands[kind], 'writeConcern': concern}
                database = 'admin' if kind == 'bulkWrite' else db.name
                reply = raw_command(address, database, command)
                stored = [row.raw.hex() for row in db.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument)).find().sort('_id', 1)]
                captures.append({'case': label, 'database': database, 'command': BSON.encode(command).hex(), 'reply': reply.raw.hex(), 'rows': stored, 'collections': sorted(db.list_collection_names())})
                actual.append([canonical(reply), stored]); labels.append(label)
            for kind, w, i in product(['insert', 'update', 'delete', 'findAndModify', 'bulkWrite'], [0, 1, 2], range(len(values))):
                capture(['value', kind, w, i], kind, {'w': w, 'provenance': values[i]})
            for kind, i, bad, reverse in product(['update', 'findAndModify', 'bulkWrite'], [0, 2, 8, 9, 13], range(4), [False, True]):
                patch = [{'w': -1}, {'w': 2}, {'j': True, 'fsync': True}, {'unknown': 1}][bad]
                provenance = {'provenance': values[i]}
                concern = {**patch, **provenance} if reverse else {**provenance, **patch}
                capture(['phase', kind, i, bad, reverse], kind, concern)
            connection.drop_database(db.name)
        observe(captures, expected is None); compare(actual, expected, labels); expected = actual
    return len(actual)
