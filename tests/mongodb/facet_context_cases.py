"""Facet source modes, lookup bindings, error timing and cursor batches."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command


def capture(address, client, rows=None):
    if rows is None:
        rows = []
    documents = [{'_id': i, 'g': 0, 'k': k, 'den': int(i != 5)}
                 for i, k in enumerate([-1, 0, 4, 5, 9, 10])]
    bucket = {'groupBy': '$k', 'boundaries': [0, 5, 10], 'default': 'other'}
    operands = [
        {'counts': [{'$count': 'n'}], 'rows': [{'$sort': {'_id': 1}}, {'$limit': 2}]},
        {'rows': [{'$project': {'_id': 1, 'value': {'$add': ['$k', '$$bias']}}}]},
        {'groups': [{'$group': {'_id': '$$bias', 'sum': {'$sum': '$k'}}}]},
        {'buckets': [{'$bucket': bucket}]},
        {'groups': [{'$group': {'_id': {'$divide': [1, '$den']}, 'n': {'$sum': 1}}}]},
        {'first': [{'$limit': 1}], 'bad': [{'$project': {'v': {'$divide': [1, '$den']}}}]},
        {'buckets': [{'$bucket': {**bucket, 'boundaries': ['$$bias', 20], 'default': 'other'}}]},
        {'joined': [{'$lookup': {'from': 'samples', 'let': {'v': '$k'},
                                'pipeline': [{'$match': {'$expr': {'$eq': ['$k', '$$v']}}},
                                             {'$project': {'_id': 1, 'bias': '$$bias'}}], 'as': 'inner'}}]}
    ]
    tails = [[], [{'$limit': 1}]]
    sources = ['collection', 'documents', 'lookup', 'correlated', 'keyed', 'lookup_documents']
    with client(address) as connection:
        db = connection.facet_context_probe
        connection.drop_database(db.name)
        db.samples.insert_many(documents)
        db.outer.insert_many([{'_id': i, 'g': 0, 'bias': bias}
                              for i, bias in enumerate([0, 10, 0])])
        for source, operand, tail, first in product(sources, range(8), range(2), [0, 1, 101]):
            pipeline = [{'$facet': operands[operand]}] + tails[tail]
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


def facet_contexts(addresses, client):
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
