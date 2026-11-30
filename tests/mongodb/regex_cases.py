"""PCRE2 query semantics, parser failures and cursor behavior."""
from datetime import datetime
import struct

from bson import BSON, Binary, Code, Regex
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from pymongo.errors import OperationFailure
from predicate_cases import raw_document
from sort_cases import drain


def regex_cases(addresses, client):
    values = ['', 'a', 'A', 'ab', 'aa', 'abc', 'aba', 'abb', 'b', 'ba', 'a.b', 'a\nb',
              'b\na', 'a\rb', 'a\r\nb', 'a\0b', 'é', 'É', 'e\u0301', 'Ω', '1', '١',
              ' ', '\t', '\v', '\u00a0', '😀', 'xxaYY', 'abc\n', 'a#b', None, 1, True,
              Binary(b'a'), Code('a'), Code('a', {}), datetime(2020, 1, 1),
              Regex('a'), Regex('a', 'i'), Regex('a', 'im'), Regex('['),
              [], ['a', 'b'], ['A', 'c'], [['a']], [None, 'a'], [{'b': 'ab'}],
              {'b': 'a'}, {'b': ['ab']}, [[{'b': 'a'}]], [1, {'0': 'a'}]]
    rows = [{'_id': 0}] + [{'_id': index+1, 'a': value} for index, value in enumerate(values)]
    for value in ['a', 'é', 'a\0b']:
        encoded = value.encode()
        rows.append(raw_document(BSON.encode({'_id': len(rows)})[4:-1]
                                 + b'\x0ea\0' + struct.pack('<i', len(encoded)+1) + encoded + b'\0'))
    patterns = ['', 'a', '^a', 'a$', '^a$', 'a.b', 'a.*b', '[ab]+', '(a)\\1', '(?i)a(?-i)b',
                '(?<=a)b', '(?<!a)b', '(a)?(?(1)b|a)', '(?<letter>a)\\k<letter>', '(?R)?a',
                '(?>a|ab)b', 'a++b', 'a\\Kb', '(?=a)', '\\Aabc\\z', '\\Aabc\\Z', '\\w+',
                '\\d', '\\s', '\\b', '\\p{L}+', '(*UCP)\\w+', '(*UCP)\\d', '\\X',
                'é', '^.$', '\\Q.\\E', 'a # comment\n b', 'a\\x00b', '(*CRLF)^a$',
                '(*ANYCRLF)^a$', '(*UTF)a', '(*LIMIT_MATCH=10)(a+)+b', '\\C', '(\\C)\\C',
                '\\C\\C', '\\C\\K\\C', '(?=(\\C))..']
    conditions = [{'$regex': pattern, '$options': options} for pattern in patterns
                  for options in ['', 'i', 'm', 's', 'x', 'u']]
    queries = [{path: condition} for path in ['a', 'a.0', 'a.b'] for condition in conditions]
    for value in [Regex('a'), Regex('a', 'i'), Regex('^a$', 'im'), Regex('é'), Regex('[')]:
        for path in ['a', 'a.0', 'a.b']:
            queries += [{path: value}, {path: {'$eq': value}}, {path: {'$not': value}},
                        {path: {'$in': [None, value]}}, {path: {'$nin': [None, value]}},
                        {path: {'$all': [value]}}, {path: {'$all': [value, Regex('b')]}},
                        {path: {'$elemMatch': {'$regex': value}}}]
    for flags in ['', 'i', 'im', 'mi', 'ii', 'u', 'g', 'l', 'z', 'I', 'i\0']:
        for value in ['a', Regex('a'), Regex('a', 'i')]:
            queries += [{'a': {'$regex': value, '$options': flags}},
                        {'a': {'$options': flags, '$regex': value}}]
    invalid = [{'$regex': value} for value in [None, True, 1, {}, [], Binary(b'a'), Code('a'), Code('a', {})]]
    invalid += [{'$regex': 'a', '$options': value} for value in [None, 1, True, {}, [], Regex('i'), Code('i')]]
    invalid += [{'$options': value} for value in ['i', None, 1, {}, []]]
    invalid += [{'$regex': value} for value in ['[', '(?', '*', 'a{99999999}', '(?<=a{1,3})b',
                                              '(?<x>a)(?<x>b)', '(?bad)', 'a\0b', '\\',
                                              '('*251 + 'a' + ')'*251, 'a'*40000]]
    invalid += [{'$in': [{'$regex': 'a'}]}, {'$nin': [{'$regex': 'a'}]}, {'$all': [{'$regex': 'a'}]},
                {'$in': ['a', Regex('[')]}, {'$all': [Regex('a'), {'$elemMatch': {'$regex': 'b'}}]},
                {'$ne': Regex('a')}, {'$gt': Regex('a')}, {'$not': {'$regex': '['}},
                {'$regex': '[', '$options': 'g'}, {'$options': 'g', '$regex': '['}]
    queries += [{'a': condition} for condition in invalid]
    queries += [{'$or': [{}, {'a': condition}]} for condition in invalid]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            database = connection.regex_compatibility
            collection = database.rows
            collection.insert_many(rows)
            actual = []
            # Driver Regex constructors normalize flags. Raw BSON must preserve
            # order and duplicates through storage, sorting, projection and the
            # response encoder, since stored-regex equality compares flag text.
            raw_collection = connection.get_database('regex_compatibility', codec_options=
                CodecOptions(document_class=RawBSONDocument)).raw_flags
            raw_rows = []
            for index, flags in enumerate(['', 'i', 'ii', 'im', 'mi', 'miim', 'z']):
                scalar = b'\x0ba\0a\0'+flags.encode()+b'\0'
                nested = raw_document(scalar)
                array = raw_document(b'\x030\0'+nested.raw)
                scope = struct.pack('<i', 4+6+len(nested.raw))+struct.pack('<i', 2)+b'x\0'+nested.raw
                row = raw_document(BSON.encode({'_id': index})[4:-1]+scalar
                    + b'\x03nested\0'+nested.raw+b'\x04array\0'+array.raw+b'\x0fcode\0'+scope)
                raw_rows.append(row)
            raw_collection.insert_many(raw_rows)
            assert [row.raw for row in raw_collection.find().sort('_id')] == [row.raw for row in raw_rows]
            for index, flags in enumerate(['', 'i', 'ii', 'im', 'mi', 'miim', 'z']):
                literal = raw_document(b'\x0ba\0a\0'+flags.encode()+b'\0')
                for query in [literal, {'a': {'$regex': 'a', '$options': flags}},
                              {'a': raw_document(b'\x0b$eq\0a\0'+flags.encode()+b'\0')},
                              {'nested': raw_document(b'\x0ba\0a\0'+flags.encode()+b'\0')}]:
                    try:
                        result = sorted(row['_id'] for row in raw_collection.find(query, {'_id': 1}))
                    except OperationFailure as error:
                        result = ('error', error.code)
                    if expected is not None:
                        assert result == expected[len(actual)], (flags, query, result, expected[len(actual)])
                    actual.append(result)
                identifier = raw_document(b'\x0bv\0a\0'+flags.encode()+b'\0')
                database.identifiers.insert_one(raw_document(b'\x03_id\0'+identifier.raw+BSON.encode({'marker': index})[4:-1]))
                assert database.identifiers.find_one({'_id': identifier})['marker'] == index
            for command in [
                {'find': 'raw_flags', 'sort': {'a': 1}},
                {'find': 'raw_flags', 'sort': {'_id': 1}, 'projection': {'a': 1}},
                {'find': 'raw_flags', 'sort': {'_id': 1}, 'projection': {'copy': '$a', 'code': 1}},
            ]:
                result = [row.raw for row in raw_collection.find({}, command.get('projection'))
                          .sort(list(command['sort'].items())).batch_size(2)]
                if expected is not None:
                    assert result == expected[len(actual)], (command, result, expected[len(actual)])
                actual.append(result)
            offset = len(actual)
            for index, query in enumerate(queries):
                try:
                    result = sorted(row['_id'] for row in collection.find(query, {'_id': 1}).batch_size(3))
                except OperationFailure as error:
                    result = ('error', error.code)
                if expected is not None:
                    assert result == expected[offset+index], (index, query, result, expected[offset+index])
                actual.append(result)
            for condition in invalid:
                try:
                    list(database.missing.find({'a': condition}))
                except OperationFailure as error:
                    result = error.code
                else:
                    raise AssertionError(('invalid regex accepted', condition))
                if expected is not None:
                    assert result == expected[len(actual)], (condition, result, expected[len(actual)])
                actual.append(result)
            for condition in [{'$regex': '^a'}, {'$not': Regex('a')}, {'$in': [Regex('b'), None]},
                              {'$regex': 'a', '$options': 'i'}, {'$all': [Regex('a'), Regex('b')]}]:
                result = sorted(BSON.encode(row) for row in collection.find({}, {'a': {'$elemMatch': condition}}))
                if expected is not None:
                    assert result == expected[len(actual)], (condition, result, expected[len(actual)])
                actual.append(result)
                database.deleted.insert_many(rows)
                selected = list(collection.find({'a': condition}, {'_id': 1}))
                removed = database.deleted.delete_one({'a': condition}).deleted_count
                removed += database.deleted.delete_many({'a': condition}).deleted_count
                assert removed == len(selected)
                assert list(database.deleted.find({'a': condition})) == []
                database.deleted.drop()
            before = sorted(row['_id'] for row in collection.find({}, {'_id': 1}))
            for index, condition in enumerate(invalid):
                response = database.command({'delete': 'rows', 'deletes': [
                    {'q': {'$or': [{}, {'a': condition}]}, 'limit': 0}]})
                assert response['n'] == 0 and response['writeErrors'], (condition, response)
                assert response['writeErrors'][0]['code'] == actual[offset+len(queries)-len(invalid)+index][1]
            assert sorted(row['_id'] for row in collection.find({}, {'_id': 1})) == before
            # The execution error is deferred with batchSize 0 and must remove
            # the cursor when the first getMore attempts to match a character.
            database.boundary.insert_one({'_id': 1, 'a': 'é'})
            cursor = database.command({'find': 'boundary', 'filter': {'a': {'$regex': '\\C'}}, 'batchSize': 0})['cursor']
            assert cursor['id'] and cursor['firstBatch'] == []
            for code in [12407700, 43]:
                try:
                    database.command({'getMore': cursor['id'], 'collection': 'boundary'})
                except OperationFailure as error:
                    assert error.code == code, error
                else:
                    raise AssertionError('UTF-8 boundary error did not invalidate the cursor')
            # PCRE2 limits are engine configuration, even if a pattern requests
            # a higher limit. Match/depth-limit failures count as nonmatches.
            database.limits.insert_many([{'_id': index, 'a': 'a'*count+'b'}
                                        for index, count in enumerate([8, 12, 16, 18, 20, 24, 40, 2000, 5000])])
            for pattern in ['^(a+)+$', '(*LIMIT_MATCH=10000000)^(a+)+$',
                            '(*LIMIT_DEPTH=10000000)^(a)+b$', '^(a)+b$']:
                result = sorted(row['_id'] for row in drain(database, {'find': 'limits',
                    'filter': {'a': {'$regex': pattern}}, 'projection': {'_id': 1}, 'batchSize': 0}))
                if expected is not None:
                    assert result == expected[len(actual)], (pattern, result, expected[len(actual)])
                actual.append(result)
            expected = actual
    with client(addresses[0]) as connection:
        database = connection.regex_retention
        database.rows.insert_one({'_id': 1, 'a': ['a1']})
        condition = {'$in': [Regex(f'a{index}') for index in range(400)]}
        for options in [{'filter': {'a': condition}}, {'projection': {'a': {'$elemMatch': condition}}}]:
            cursors = []
            try:
                for _ in range(20):
                    try:
                        response = database.command({'find': 'rows', 'batchSize': 0, **options})
                    except OperationFailure as error:
                        assert error.code == 125
                        break
                    cursors.append(response['cursor']['id'])
                else:
                    raise AssertionError('compiled regex storage escaped cursor accounting')
                assert cursors
            finally:
                database.command({'killCursors': 'rows', 'cursors': cursors})
            cursor = database.command({'find': 'rows', 'batchSize': 0, **options})['cursor']['id']
            database.command({'killCursors': 'rows', 'cursors': [cursor]})
    return len(expected)
