"""Write concern ordering relative to namespaces, pipeline names and option conflicts."""
from itertools import product
from bson import BSON
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command, canonical


def observe(rows, reference):
    pass


def shared_concern_order(addresses, client):
    expected = None
    for address in reversed(addresses):
        actual, labels, captures = [], [], []
        with client(address) as connection:
            db = connection.shared_concern_order
            def capture(label, command, database):
                connection.drop_database(db.name)
                db.rows.insert_one({'_id': 1, 'n': 1})
                reply = raw_command(address, database, command)
                stored = [row.raw.hex() for row in db.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument)).find().sort('_id', 1)]
                captures.append({'case': label, 'database': database, 'command': BSON.encode(command).hex(), 'reply': reply.raw.hex(), 'rows': stored, 'collections': sorted(db.list_collection_names())})
                actual.append([canonical(reply), stored]); labels.append(label)
            for concern, option, reverse in product([None, {}, {'w': 2}], range(8), [False, True]):
                pairs = [[('update', [{'$unknown': {}}]), ('query', [])],
                         [('update', [{'$unknown': {}}]), ('remove', True)],
                         [('update', [{'$unknown': {}}]), ('arrayFilters', [])],
                         [('update', [{'$unknown': {}}]), ('let', [])],
                         [('update', [None]), ('query', [])],
                         [('writeConcern', []), ('query', [])],
                         [('writeConcern', None), ('query', [])],
                         [('update', [{'$set': {'n': 2}}]), ('remove', True)]][option]
                if reverse: pairs.reverse()
                patch = dict(pairs)
                base = {k: v for k, v in {'query': {'_id': 1}, 'update': {'$inc': {'n': 1}}, 'upsert': True}.items() if k not in patch}
                command = {'findAndModify': 'rows', **base, **patch}
                if 'writeConcern' not in command and concern is not None: command['writeConcern'] = concern
                capture(['findAndModify', concern, option, reverse], command, db.name)
            for concern, option, reverse in product([None, {}, {'w': 2}], range(8), [False, True]):
                base = {'ops': [{'update': 0, 'filter': {'_id': 1}, 'updateMods': {'$inc': {'n': 1}}}], 'nsInfo': [{'ns': db.name + '.rows'}]}
                key, value = [('nsInfo', [{'ns': '.rows'}]), ('nsInfo', [{'ns': db.name + '.'}]),
                              ('ops', [{'update': 1, 'filter': {'_id': 1}, 'updateMods': {'$inc': {'n': 1}}}]),
                              ('nsInfo', []), ('let', {'Bad': 1}), ('ops', [{'update': 0, 'filter': {'_id': 1}, 'updateMods': [{'$unknown': {}}]}]),
                              ('$db', db.name), ('nsInfo', [{'ns': 'missingdot'}])][option]
                parts = [(key, value)]
                if concern is not None: parts.append(('writeConcern', concern))
                if reverse: parts.reverse()
                command = {'bulkWrite': 1, **{k: v for k, v in base.items() if k != key}, **dict(parts)}
                database = command.pop('$db', 'admin')
                capture(['bulkWrite', concern, option, reverse], command, database)
            connection.drop_database(db.name)
        observe(captures, expected is None); compare(actual, expected, labels); expected = actual
    return len(actual)
