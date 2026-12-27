"""Multiple invalid DDL fields, namespace validation and rename lookup ordering."""
from itertools import product
from bson import BSON
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command, canonical


def observe(rows, reference):
    pass


def ddl_envelope_order(addresses, client):
    expected = None
    codec = CodecOptions(document_class=RawBSONDocument)
    for address in reversed(addresses):
        actual, labels, captures = [], [], []
        with client(address) as connection:
            db = connection.ddl_envelope_order
            def capture(label, command, present=True):
                connection.drop_database(db.name)
                if present:
                    db.keep.insert_one({'_id': 1, 'n': 1})
                database = 'admin' if 'renameCollection' in command else db.name
                reply = raw_command(address, database, command)
                collections = sorted(db.list_collection_names())
                stored = {name: [row.raw.hex() for row in db[name].with_options(codec_options=codec).find().sort('_id', 1)] for name in collections}
                indexes = {name: [dict(spec) for spec in db[name].list_indexes()] for name in collections}
                captures.append({'case': label, 'database': database, 'command': BSON.encode(command).hex(), 'reply': reply.raw.hex(), 'rows': stored, 'collections': collections, 'indexes': {name: [BSON.encode(spec).hex() for spec in specs] for name, specs in indexes.items()}})
                actual.append([canonical(reply), stored, collections, indexes]); labels.append(label)
            for kind, root, reverse in product(['create', 'drop', 'createIndexes', 'dropIndexes'], [None, 0, '', '.rows', 'bad\0name'], [False, True]):
                parts = [('unknown', 1), ('writeConcern', {'w': 2})]
                if reverse: parts.reverse()
                command = {kind: root}
                if kind == 'createIndexes': command['indexes'] = [{'key': {'n': 1}, 'name': 'n_1'}]
                if kind == 'dropIndexes': command['index'] = 'n_1'
                capture([kind, root, reverse], {**command, **dict(parts)})
            for kind, root in product(['createIndexes', 'dropIndexes'], [None, 0, '', '.rows', 'bad\0name']):
                capture(['index_field', kind, root], {kind: root, 'indexes' if kind == 'createIndexes' else 'index': 1})
            for root, reverse in product([None, 0, '1'], [False, True]):
                parts = [('unknown', 1), ('writeConcern', {'w': 2})]
                if reverse: parts.reverse()
                capture(['dropDatabase', root, reverse], {'dropDatabase': root, **dict(parts)})
            for source, target, present in product(['rows', 'keep'], ['moved', 'keep'], [False, True]):
                capture(['rename_lookup', source, target, present], {'renameCollection': db.name + '.' + source, 'to': db.name + '.' + target}, present)
            for source, target, concern in product(['', '.rows', db.name + '.', db.name + '.rows'], ['', '.rows', db.name + '.moved'], [{}, {'w': 2}]):
                capture(['rename_namespace', source, target, concern], {'renameCollection': source, 'to': target, 'writeConcern': concern})
            connection.drop_database(db.name)
        observe(captures, expected is None); compare(actual, expected, labels); expected = actual
    return len(actual)
