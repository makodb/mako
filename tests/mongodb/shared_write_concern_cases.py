"""Reference behavior for write concerns in findAndModify and bulkWrite."""
from itertools import product
from bson import BSON, Decimal128, Int64
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command, canonical


def observe(rows, reference):
    pass


def shared_write_concerns(addresses, client):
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
            db = connection.shared_write_concern
            for kind, concern, action in product(['findAndModify', 'bulkWrite'], range(len(concerns)), range(3)):
                connection.drop_database(db.name)
                db.rows.insert_many([{'_id': 1, 'n': 1}, {'_id': 2, 'n': 2}, {'_id': 3, 'n': 3}])
                db.rows.create_index('n', name='unique_n', unique=True)
                update = [{'$inc': {'n': 10}}, {'$set': {'n': 2}}, {'$unknown': {'n': 1}}][action]
                if kind == 'findAndModify':
                    command = {'findAndModify': 'rows', 'query': {'_id': 1}, 'update': update, 'new': True}
                    database = db.name
                else:
                    command = {'bulkWrite': 1, 'ordered': False, 'errorsOnly': False,
                               'nsInfo': [{'ns': db.name + '.rows'}],
                               'ops': [{'update': 0, 'filter': {'_id': 1}, 'updateMods': update},
                                       {'update': 0, 'filter': {'_id': 3}, 'updateMods': {'$inc': {'n': 10}}}]}
                    database = 'admin'
                command['writeConcern'] = concerns[concern]
                reply = raw_command(address, database, command)
                assert reply.get('cursor', {}).get('id', 0) == 0
                stored = [row.raw.hex() for row in db.rows.with_options(codec_options=codec).find().sort('_id', 1)]
                label = [kind, concern, action]
                captures.append({'case': label, 'database': database, 'command': BSON.encode(command).hex(),
                                 'reply': reply.raw.hex(), 'rows': stored,
                                 'collections': sorted(db.list_collection_names())})
                actual.append([canonical(reply), stored])
                labels.append(label)
            connection.drop_database(db.name)
        observe(captures, expected is None)
        compare(actual, expected, labels)
        expected = actual
    return len(actual)
