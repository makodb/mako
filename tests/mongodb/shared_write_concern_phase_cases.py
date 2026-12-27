"""Command IDL and execution ordering around write concern extraction."""
from itertools import product
from bson import BSON
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command, canonical


def observe(rows, reference):
    pass


def shared_write_concern_phases(addresses, client):
    expected = None
    concerns = [None, {'w': -1}, {'w': 2}, {'j': True, 'fsync': True}]
    for address in reversed(addresses):
        actual, labels, captures = [], [], []
        with client(address) as connection:
            db = connection.shared_concern_phase
            for kind, present, wc, index, reverse in product(['findAndModify', 'bulkWrite'], [False, True], range(4), range(8), [False, True]):
                connection.drop_database(db.name)
                if present:
                    db.rows.insert_one({'_id': 1, 'n': 1})
                if kind == 'findAndModify':
                    base = {'query': {'_id': 1}, 'update': {'$inc': {'n': 10}}, 'new': True, 'upsert': True}
                    option = [('query', []), ('update', None), ('update', [{'$unknown': {}}]),
                              ('hint', 1), ('sort', []), ('remove', True), ('fields', []), ('unknown', 1)][index]
                    target, database = 'rows', db.name
                else:
                    base = {'ops': [{'update': 0, 'filter': {'_id': 1}, 'updateMods': {'$inc': {'n': 10}}, 'upsert': True}],
                            'nsInfo': [{'ns': db.name + '.rows'}]}
                    option = [('ops', []), ('ops', [{}]), ('ops', [{'update': 0, 'filter': [], 'updateMods': {}}]),
                              ('ops', [{'update': 0, 'filter': {}, 'updateMods': {'$unknown': {}}}]),
                              ('nsInfo', [{}]), ('cursor', []), ('ordered', 0), ('unknown', 1)][index]
                    target, database = 1, 'admin'
                field, value = option
                parts = [(field, value), ('writeConcern', concerns[wc])]
                if reverse:
                    parts.reverse()
                command = {kind: target, **{key: val for key, val in base.items() if key != field}, **dict(parts)}
                reply = raw_command(address, database, command)
                stored = [row.raw.hex() for row in db.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument)).find().sort('_id', 1)]
                label = [kind, present, wc, index, reverse]
                captures.append({'case': label, 'database': database, 'command': BSON.encode(command).hex(),
                                 'reply': reply.raw.hex(), 'rows': stored, 'collections': sorted(db.list_collection_names())})
                actual.append([canonical(reply), stored, captures[-1]['collections']])
                labels.append(label)
            connection.drop_database(db.name)
        observe(captures, expected is None)
        compare(actual, expected, labels)
        expected = actual
    return len(actual)
