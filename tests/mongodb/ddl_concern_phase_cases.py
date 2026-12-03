"""Collection/index envelope errors relative to write concern validation."""
from itertools import product
from bson import BSON
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command, canonical


def observe(rows, reference):
    pass


def ddl_concern_phases(addresses, client):
    expected = None
    codec = CodecOptions(document_class=RawBSONDocument)
    for address in reversed(addresses):
        actual, labels, captures = [], [], []
        with client(address) as connection:
            db = connection.ddl_concern_phase
            specs = {
                'create': ({'create': 'rows'}, [('create', 0), ('create', None), ('create', ''), ('unknown', 1)]),
                'drop': ({'drop': 'rows'}, [('drop', 0), ('drop', None), ('drop', ''), ('unknown', 1)]),
                'dropDatabase': ({'dropDatabase': 1}, [('dropDatabase', 0), ('dropDatabase', None), ('dropDatabase', '1'), ('unknown', 1)]),
                'renameCollection': ({'renameCollection': db.name + '.rows', 'to': db.name + '.moved'},
                    [('to', 'MISSING'), ('to', None), ('to', 1), ('to', ''), ('to', '.rows'), ('to', db.name + '.'), ('dropTarget', []), ('unknown', 1)]),
                'createIndexes': ({'createIndexes': 'rows', 'indexes': [{'key': {'m': 1}, 'name': 'm_1'}]},
                    [('indexes', 'MISSING'), ('indexes', None), ('indexes', []), ('indexes', {}), ('indexes', [None]), ('indexes', [{}]), ('commitQuorum', True), ('commitQuorum', 1), ('unknown', 1), ('createIndexes', None), ('createIndexes', 1), ('createIndexes', '')]),
                'dropIndexes': ({'dropIndexes': 'rows', 'index': 'n_1'},
                    [('index', 'MISSING'), ('index', None), ('index', 1), ('index', [1]), ('index', {}), ('index', '_id_'), ('unknown', 1), ('dropIndexes', None), ('dropIndexes', 1), ('dropIndexes', '')]),
            }
            for kind, (base, faults) in specs.items():
                for fault, concern, reverse in product(range(len(faults)), range(6), [False, True]):
                    connection.drop_database(db.name)
                    db.rows.insert_many([{'_id': 1, 'n': 1}, {'_id': 2, 'n': 2}])
                    db.rows.create_index('n', name='n_1')
                    field, value = faults[fault]
                    command = {k: v for k, v in base.items() if k != field}
                    patch = [(field, value)] if value != 'MISSING' else []
                    parts = [('writeConcern', [None, 1, {'w': -1}, {'w': 2}, {'j': True, 'fsync': True}, {}][concern]), *patch]
                    if reverse: parts.reverse()
                    command.update(parts)
                    # The command name must remain first even when its value changes.
                    command = {kind: command[kind], **{k: v for k, v in command.items() if k != kind}}
                    database = 'admin' if kind == 'renameCollection' else db.name
                    reply = raw_command(address, database, command)
                    collections = sorted(db.list_collection_names())
                    stored = {name: [row.raw.hex() for row in db[name].with_options(codec_options=codec).find().sort('_id', 1)] for name in collections}
                    indexes = {name: [dict(spec) for spec in db[name].list_indexes()] for name in collections}
                    label = [kind, fault, concern, reverse]
                    captures.append({'case': label, 'database': database, 'command': BSON.encode(command).hex(), 'reply': reply.raw.hex(), 'rows': stored, 'collections': collections, 'indexes': {name: [BSON.encode(spec).hex() for spec in specs] for name, specs in indexes.items()}})
                    actual.append([canonical(reply), stored, collections, indexes]); labels.append(label)
            connection.drop_database(db.name)
        observe(captures, expected is None); compare(actual, expected, labels); expected = actual
    return len(actual)
