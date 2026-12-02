"""Keep deprecated BSON types visible through raw group replies."""
from itertools import product

from bson import BSON
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from pymongo.errors import OperationFailure

from aggregate_cases import compare


def raw_grouped(database, pipeline, hint):
    database = database.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
    command = {'aggregate': 'rows', 'pipeline': pipeline, 'cursor': {}}
    if hint is not None: command['hint'] = hint
    try:
        cursor = database.command(command, codec_options=database.codec_options)['cursor']
        rows = [row.raw.hex() for row in cursor['firstBatch']]
        while cursor['id']:
            cursor = database.command({'getMore': cursor['id'], 'collection': 'rows'}, codec_options=database.codec_options)['cursor']
            rows.extend(row.raw.hex() for row in cursor['nextBatch'])
        return ('rows', sorted(rows))
    except OperationFailure as error:
        return ('error', error.code, error.details.get('codeName'))


def group_bson_types(addresses, client):
    def raw(document, old, new):
        return RawBSONDocument(BSON.encode(document).replace(old, new))
    sources = [
        raw({'_id': 0, 'v': None}, b'\x0av\0', b'\x06v\0'),
        {'_id': 1, 'v': None}, {'_id': 2},
        raw({'_id': 3, 'v': 'x'}, b'\x02v\0', b'\x0ev\0'),
        {'_id': 4, 'v': 'x'},
        raw({'_id': 5, 'v': {'a': 'x'}}, b'\x02a\0', b'\x0ea\0'),
        raw({'_id': 6, 'v': ['x']}, b'\x020\0', b'\x0e0\0'),
    ]
    prefixes = [[], [{'$set': {'unused': 1}}], [{'$match': {'_id': 3}}],
                [{'$match': {'_id': {'$eq': 3}}}], [{'$match': {'_id': {'$gte': 3}}}],
                [{'$project': {'v': 1}}], [{'$project': {'unused': 0}}]]
    cases = []
    for prefix, hint, key in product(prefixes, [None, '_id_', {'$natural': 1}],
                                    ['$v', {'x': '$v'}, ['$v'], None]):
        group = {'_id': key, 'n': {'$count': {}}}
        # Array order for $push is defined by this explicit input sort. Sets
        # are tested below with a single contributing document.
        group.update({op[1:]: {op: '$v'} for op in ['$first', '$last', '$min', '$max', '$push']})
        cases.append((prefix + [{'$sort': {'_id': 1}}, {'$group': group}], hint))
    operands = ['$v', '$$ROOT', {'x': '$v'}, {'x': '$v.a'},
                {'$ifNull': ['$v', []]}, {'$literal': sources[3]['v']}]
    # Rebuild the scalar literal as raw BSON; normal driver decoding erases it.
    operands[-1] = raw({'$literal': 'x'}, b'\x02$literal\0', b'\x0e$literal\0')
    for source, classic, hint, operand, operator in product([0, 3, 5, 6], [False, True],
            [None, '_id_'], operands, ['$first', '$push', '$addToSet', '$mergeObjects']):
        prefix = [{'$match': {'_id': source}}]
        if classic: prefix += [{'$set': {'unused': 1}}]
        cases.append((prefix + [{'$group': {'_id': None, 'n': {operator: operand}}}], hint))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_bson_types
            connection.drop_database(db.name)
            db.rows.insert_many(sources)
            results = [raw_grouped(db, pipeline, hint) for pipeline, hint in cases]
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)
