"""sortByCount results, cursor batches, lookup bindings and prefix caches."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command


def capture(address, client, rows=None):
    if rows is None:
        rows = []
    documents = [{'_id': i, 'g': 0, 'k': k, 'den': int(i != 5)}
                 for i, k in enumerate([0, 0, 0, 1, 1, 2])]
    operands = ['$k', {'$add': ['$k', '$$bias']},
                {'$divide': [1, '$den']}, {'$literal': 'constant'}]
    tails = [[], [{'$limit': 1}], [{'$skip': 1}],
             [{'$match': {'count': {'$gte': 2}}}], [{'$match': {'_id': {'$gte': 1}}}]]
    sources = ['collection', 'documents', 'lookup', 'correlated', 'keyed', 'lookup_documents']
    with client(address) as connection:
        db = connection.sort_by_count_context_probe
        connection.drop_database(db.name)
        db.samples.insert_many(documents)
        db.outer.insert_many([{'_id': i, 'g': 0, 'bias': bias}
                              for i, bias in enumerate([0, 10, 0])])
        for source, operand, tail, first in product(sources, range(4), range(5), [0, 1, 101]):
            pipeline = [{'$sortByCount': operands[operand]}] + tails[tail]
            collection = 'samples'
            if source == 'documents':
                collection = 1
                pipeline = [{'$documents': documents}] + pipeline
            elif source not in ['collection', 'documents']:
                lookup = {'from': 'samples', 'pipeline': pipeline, 'as': 'joined'}
                if source in ['correlated', 'keyed', 'lookup_documents']:
                    lookup['let'] = {'bias': '$bias'}
                if source == 'keyed':
                    lookup.update(localField='g', foreignField='g')
                if source == 'lookup_documents':
                    del lookup['from']
                    lookup['pipeline'] = [{'$documents': documents}] + pipeline
                collection = 'outer'
                pipeline = [{'$sort': {'_id': 1}}, {'$lookup': lookup}]
            command = {'aggregate': collection, 'pipeline': pipeline,
                       'let': {'bias': 1}, 'cursor': {'batchSize': first}}
            row = {'case': [source, operand, tail, first], 'requests': [], 'replies': [], 'trace': []}
            rows.append(row)
            cursor_id = None
            cursor_collection = None
            for _ in range(30):
                row['requests'].append(BSON.encode(command).hex())
                reply = raw_command(address, db.name, command)
                row['replies'].append(reply.raw.hex())
                body = BSON(reply.raw).decode()
                if not body['ok']:
                    if body['code'] == 43:
                        assert cursor_id is not None and body['errmsg'] == f'cursor id {cursor_id} not found'
                        body['errmsg'] = 'cursor id <CURSOR_ID> not found'
                    row['trace'].append(['error', body])
                    if cursor_id is None or body['code'] == 43:
                        break
                else:
                    cursor = body['cursor']
                    cursor_id = cursor['id']
                    assert cursor['ns'].startswith(db.name + '.')
                    cursor_collection = cursor['ns'][len(db.name) + 1:]
                    row['trace'].append([bool(cursor_id), cursor['ns'],
                                         [BSON.encode(d).hex() for d in cursor.get('firstBatch', cursor.get('nextBatch'))]])
                    if not cursor_id:
                        break
                command = {'getMore': cursor_id, 'collection': cursor_collection,
                           'batchSize': max(first, 1)}
            else:
                raise AssertionError(('cursor did not exhaust', row['case']))
        connection.drop_database(db.name)
    return rows


def normalized(rows):
    return [row['trace'] for row in rows]


def observe(rows, reference):
    pass


def sort_by_count_contexts(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        observe(rows, expected is None)
        actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
