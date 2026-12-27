"""Stats track committed writes and database/index lifecycle operations."""
from bson import BSON, Decimal128, Int64, Binary
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command
from database_stats_cases import summary
import hashlib


def observe(rows, reference):
    pass


def state(db):
    codec = CodecOptions(document_class=RawBSONDocument)
    result = {}
    for name in sorted(db.list_collection_names()):
        result[name] = {
            'rows': sorted((len(row.raw), hashlib.sha256(row.raw).hexdigest())
                           for row in db[name].with_options(codec_options=codec).find()),
            'indexes': [BSON.encode(dict(spec)).hex() for spec in db[name].list_indexes()],
        }
    return result


def database_stats_lifecycle(addresses, client):
    expected = None
    names = ['database_stats_lifecycle_a', 'database_stats_lifecycle_b']
    for address in reversed(addresses):
        actual, labels, captures = [], [], []
        with client(address) as connection:
            for name in names: connection.drop_database(name)
            first, second = [connection[name] for name in names]

            def check(step, existing):
                for db in [first, second]:
                    before = state(db)
                    count = sum(len(collection['rows']) for collection in before.values())
                    size = sum(length for collection in before.values() for length, _ in collection['rows'])
                    for scale in [1, 3]:
                        for free in [False, True]:
                            command = {'dbStats': 1, 'scale': scale, 'freeStorage': free}
                            reply = raw_command(address, db.name, command)
                            value = summary(reply, db.name in existing)
                            assert reply['collections'] == len(before)
                            assert reply['objects'] == count and reply['dataSize'] == size / scale
                            assert reply['avgObjSize'] == (size / count if count else 0.0)
                            assert reply['indexes'] == sum(len(collection['indexes']) for collection in before.values())
                            label = [step, db.name, scale, free]
                            captures.append({'case': label, 'command': BSON.encode(command).hex(),
                                             'reply': reply.raw.hex(), 'state': before, 'summary': value})
                            actual.append([value, before]); labels.append(label)
                    assert state(db) == before

            check('missing', [])
            first.create_collection('empty'); check('empty_collection', [names[0]])
            first.rows.insert_many([{'_id': 1, 'n': Int64(7), 'd': Decimal128('1.25')},
                                    {'_id': 2, 'n': 2, 'binary': Binary(b'\0\xffpayload')}])
            check('insert', [names[0]])
            first.rows.create_index('n', name='n_1'); check('create_index', [names[0]])
            first.rows.update_one({'_id': 1}, {'$set': {'payload': 'λ' * 8192}})
            check('grow', [names[0]])
            first.rows.replace_one({'_id': 2}, {'_id': 2, 'n': 3}); check('shrink', [names[0]])
            large_id = 'q' * (1024 * 1024 + 20)
            first.rows.insert_one({'_id': large_id, 'n': 4}); check('large_identifier', [names[0]])
            first.rows.delete_one({'_id': large_id}); check('delete_large_identifier', [names[0]])
            connection.admin.command({'renameCollection': names[0] + '.rows', 'to': names[1] + '.rows'})
            check('cross_database_rename', names)
            second.rows.drop_index('n_1'); check('drop_index', names)
            first.empty.drop(); check('last_collection_drop', names)
            connection.drop_database(names[0]); check('drop_database', [names[1]])
            connection.drop_database(names[1]); second.new.insert_one({'_id': 9})
            check('recreate_database', [names[1]])
            second.new.drop(); check('last_recreated_collection', [names[1]])
            for name in names: connection.drop_database(name)
        observe(captures, expected is None); compare(actual, expected, labels); expected = actual
    return len(actual)
