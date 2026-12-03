"""Write result size limits run after execution and only for acknowledged replies."""
import hashlib
from itertools import product
from bson import BSON, Binary
from aggregate_cases import compare
from bulk_write_cases import raw_command, canonical
from write_reply_cases import summarize


def observe(rows, reference):
    pass


def write_ack_resources(addresses, client):
    expected = None
    concerns = [{'w': 1}, {'w': 0}, {'w': 0, 'j': True}]
    for address in reversed(addresses):
        actual, labels, captures = [], [], []
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.write_ack_resources
            for kind, ordered, concern, size in product(['update', 'delete'], [False, True], range(3), [8396721, 8396722]):
                connection.drop_database(db.name)
                db.rows.insert_many([{'_id': 0, 'v': Binary(b'a' * size), 'r': 0}, {'_id': 1, 'r': 0}, {'_id': 2, 'r': 0}])
                bad = {'$convert': {'input': '$v', 'to': 'string', 'format': 'uuid'}}
                if kind == 'update':
                    ops = [{'q': {'_id': i}, 'u': [{'$set': {'r': 1}}, {'$set': {'fail': bad}}] if i == 0 else {'$inc': {'r': 1}}} for i in [1, 0, 2]]
                    command = {'update': 'rows', 'updates': ops}
                else:
                    ops = [{'q': {'_id': i, **({'$expr': {'$eq': [bad, 'x']}} if i == 0 else {})}, 'limit': 1} for i in [1, 0, 2]]
                    command = {'delete': 'rows', 'deletes': ops}
                command.update(ordered=ordered, writeConcern=concerns[concern])
                raw = raw_command(address, db.name, command)
                reply = BSON(raw.raw).decode()
                result = summarize(reply)
                result['remaining'] = list(db.rows.find({}, {'_id': 1, 'r': 1}).sort('_id', 1))
                label = [kind, ordered, concern, size]
                captures.append({'case': label, 'command': BSON.encode(command).hex(), 'result': result,
                                 'reply_size': len(raw.raw), 'reply_sha256': hashlib.sha256(bytes.fromhex(canonical(raw))).hexdigest()})
                actual.append([result, captures[-1]['reply_sha256']])
                labels.append(label)
            connection.drop_database(db.name)
        observe(captures, expected is None)
        compare(actual, expected, labels)
        expected = actual
    return len(actual)
