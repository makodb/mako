"""Write diagnostic truncation, nested BSON bounds and reply framing."""
import hashlib
from itertools import product
from bson import Binary
from pymongo.errors import OperationFailure
from aggregate_cases import compare


def summarize(reply):
    def message(text):
        data = text.encode()
        return {'length': len(data), 'hash': hashlib.sha256(data).hexdigest(),
                'prefix': text[:160], 'suffix': text[-160:]}
    result = {key: value for key, value in reply.items()
              if key not in ['errmsg', 'writeErrors', 'operationTime', '$clusterTime']}
    if 'errmsg' in reply:
        result['message'] = message(reply['errmsg'])
    if 'writeErrors' in reply:
        result['errors'] = [{'index': entry['index'], 'code': entry['code'], **message(entry['errmsg'])}
                            for entry in reply['writeErrors']]
    return result


def run(addresses, client, name, cases):
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection[name]; connection.drop_database(db.name)
            previous = None; actual = []
            for size, mode, ordered, layout, subtype in cases:
                if previous != (size, subtype):
                    db.rows.delete_many({})
                    db.rows.insert_one({'_id': 0, 'v': Binary(b'a' * size, subtype), 'r': 0})
                    previous = size, subtype
                db.rows.delete_many({'_id': {'$ne': 0}})
                db.rows.insert_many([{'_id': i, 'r': 0} for i in range(1, len(layout) + 1)])
                db.rows.update_one({'_id': 0}, {'$set': {'r': 0}})
                operations = []
                for index, kind in enumerate(layout):
                    expr = {'$convert': {'input': Binary(b'x') if kind == 'E' else '$v',
                                         'to': 'string', 'format': 'uuid'}}
                    if mode == 'update':
                        operations.append({'q': {'_id': index + 1 if kind == 's' else 0},
                            'u': {'$set': {'r': 1}} if kind == 's' else
                            [{'$set': {'r': 2}}, {'$set': {'fail': expr}}]})
                    else:
                        operations.append({'q': {'_id': index + 1} if kind == 's' else
                            {'_id': 0, '$expr': {'$eq': [expr, 'x']}}, 'limit': 1})
                try:
                    reply = db.command({mode: 'rows', 'updates' if mode == 'update' else 'deletes':
                                        operations, 'ordered': ordered})
                except OperationFailure as error:
                    reply = error.details
                result = summarize(reply)
                result['remaining'] = list(db.rows.find({}, {'_id': 1, 'r': 1}).sort('_id'))
                actual.append(result)
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def write_reply_limits(addresses, client):
    cases = [(size, mode, ordered, layout, 0) for size, mode, ordered, layout in
             product([0, 524228, 524229, 4202396, 4202397, 8396721, 8396722],
                     ['update', 'delete'], [False, True], ['eee', 'ses', 'esse'])]
    return run(addresses, client, 'write_reply_limits', cases)


def write_reply_truncation(addresses, client):
    cases = [(size, mode, False, layout, subtype) for size, mode, layout, subtype in
             product([524227, 524228, 524229], ['update', 'delete'],
                     ['sse', 'ees', 'eEe', 'eeE', 'Eee', 'EEe', 'ssse', 'eee', 'eeeee'], [0, 10])]
    return run(addresses, client, 'write_reply_truncation', cases)


def write_reply_query_context(addresses, client):
    bad = {'$convert': {'input': Binary(b'x'), 'to': 'string', 'format': 'uuid'}}
    leaf = {'$expr': {'$eq': [bad, 'x']}}
    queries = [leaf, {'_id': 0, **leaf}, {'$and': [leaf]}, {'$or': [leaf]}, {'$nor': [leaf]},
               {'$and': [{'_id': 0}, leaf]}, {'$or': [{'_id': 0}, leaf]},
               {'$and': [{'$or': [leaf]}]}, {'$or': [{'_id': 0, **leaf}]},
               {'$comment': 'x', **leaf}, {'a': 1, 'b': 2, **leaf}]
    cases = [(index, mode, collection, batch) for index, mode, collection, batch in
             product(range(len(queries)), ['find', 'delete', 'update', 'aggregate'],
                     ['rows', 'empty'], [0, 101])
             if mode in ['find', 'aggregate'] or batch == 101]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.write_reply_query_context; connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0}); db.create_collection('empty'); actual = []
            for index, mode, collection, batch in cases:
                query = queries[index]
                commands = {
                    'find': {'find': collection, 'filter': query, 'batchSize': batch},
                    'delete': {'delete': collection, 'deletes': [{'q': query, 'limit': 1}]},
                    'update': {'update': collection, 'updates': [{'q': query, 'u': {'$set': {'a': 1}}}]},
                    'aggregate': {'aggregate': collection, 'pipeline': [{'$match': query}],
                                  'cursor': {'batchSize': batch}},
                }
                try:
                    reply = db.command(commands[mode])
                except OperationFailure as error:
                    reply = error.details
                actual.append(summarize(reply))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def write_reply_query_truncation(addresses, client):
    cases = list(product(range(3), [-1, 0, 1], ['update', 'delete']))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.write_reply_query_truncation; connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0}); actual = []
            for shape, delta, mode in cases:
                size = [524205, 524182, 524159][shape] + delta
                leaf = {'$expr': {'$eq': [{'$convert': {'input': Binary(b'a' * size, 10),
                    'to': 'string', 'format': 'uuid'}}, 'x']}}
                query = [leaf, {'_id': 0, **leaf}, {'$and': [{'$or': [leaf]}]}][shape]
                statement = {'q': query, 'u': {'$set': {'r': 1}}} if mode == 'update' else {'q': query, 'limit': 1}
                reply = db.command({mode: 'rows', 'updates' if mode == 'update' else 'deletes':
                                    [statement] * 3, 'ordered': False})
                actual.append(summarize(reply))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
