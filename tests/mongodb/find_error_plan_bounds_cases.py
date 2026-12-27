"""Error-reply BSON boundaries during cold and active cached plan preparation."""
from itertools import product

from bson import Binary

from aggregate_cases import compare
from find_error_cases import opening, trace


def find_error_plan_bounds(addresses, client):
    cases = list(product(['find', 'aggregate'], ['projection', 'query'], [0, 2], [0, 10], [-1, 0, 1]))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            actual = []
            for index, (kind, mode, warm, subtype, delta) in enumerate(cases):
                db = connection[f'find_error_plan_bounds_{index}']; connection.drop_database(db.name)
                context = '' if warm else 'error while multiplanner was selecting best plan :: caused by :: '
                overhead = 55 + len('ConversionFailure') + 119 + (subtype == 10) + len(context)
                size = (16793600 - overhead) // 2 + delta
                db.rows.insert_many([{'_id': i, 'v': Binary(b'a' * 16, 4)} for i in range(1, 151)])
                union = {'$or': [{'_id': {'$gte': 1, '$lt': 61}}, {'_id': {'$gte': 71, '$lt': 151}}]}
                expression = {'$convert': {'input': '$v', 'to': 'string', 'format': 'uuid'}}
                command = opening(kind, {'$and': [union, {'_id': {'$lte': 150}}]}, mode, expression, 0)
                warm_command = {**command, **({'batchSize': 1000} if kind == 'find' else {'cursor': {'batchSize': 1000}})}
                for _ in range(warm):
                    response = db.command(warm_command)
                    assert not response['cursor']['id'] and len(response['cursor']['firstBatch']) == 140
                db.rows.update_one({'_id': 90}, {'$set': {'v': Binary(b'a' * size, subtype)}})
                actual.append(trace(db, command)); connection.drop_database(db.name)
            compare(actual, expected, cases); expected = actual
    return len(cases)
