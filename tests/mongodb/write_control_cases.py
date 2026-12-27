"""Stable API checks and insert failures under acknowledged/unacknowledged writes."""
from itertools import product
from bson import BSON, Decimal128
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command, canonical


def observe(rows, reference):
    pass


def write_controls(addresses, client):
    expected = None
    codec = CodecOptions(document_class=RawBSONDocument)
    concerns = [{}, {'w': 1}, {'w': 0}, {'w': 0, 'j': True},
                {'w': 0, 'fsync': True}, {'w': 0, 'j': False},
                {'w': 0.9}, {'w': Decimal128('0.4')}, {'w': 'majority'}]
    for address in reversed(addresses):
        captures, actual, labels = [], [], []
        with client(address) as connection:
            db = connection.write_controls

            def capture(label, command):
                connection.drop_database(db.name)
                db.rows.insert_one({'_id': 1, 'n': 1})
                db.rows.create_index('n', name='unique_n', unique=True)
                reply = raw_command(address, db.name, command)
                stored = [row.raw.hex() for row in db.rows.with_options(codec_options=codec).find().sort('_id', 1)]
                captures.append({'case': label, 'command': BSON.encode(command).hex(),
                                 'reply': reply.raw.hex(), 'rows': stored,
                                 'collections': sorted(db.list_collection_names())})
                actual.append([canonical(reply), stored])
                labels.append(label)

            for kind, strict, field, index in product(
                ['insert', 'update', 'delete'], [False, True],
                ['bypassDocumentValidation', 'bypassEmptyTsReplacement', 'ordered'], range(7)
            ):
                body = {'insert': {'documents': [{'_id': 2, 'n': 2}]},
                        'update': {'updates': [{'q': {'_id': 1}, 'u': {'$inc': {'n': 2}}}]},
                        'delete': {'deletes': [{'q': {'_id': 1}, 'limit': 1}]}}[kind]
                value = [None, False, True, 0, 1, [], {}][index]
                capture(['strict', kind, strict, field, index],
                        {kind: 'rows', **body, 'apiVersion': '1', 'apiStrict': strict, field: value})
            for ordered, concern, action in product([False, True], range(9), range(5)):
                middle = [{'_id': 1, 'n': 3}, {'_id': 3, 'n': 1},
                          {'_id': [], 'n': 3}, {'_id': {'$bad': 1}, 'n': 3},
                          {'_id': 3, 'n': 3}][action]
                capture(['insert', ordered, concern, action],
                        {'insert': 'rows', 'ordered': ordered, 'writeConcern': concerns[concern],
                         'documents': [{'_id': 100, 'n': 100}, middle, {'_id': 101, 'n': 101}]})
            connection.drop_database(db.name)
        observe(captures, expected is None)
        compare(actual, expected, labels)
        expected = actual
    return len(actual)
