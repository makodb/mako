"""Rename, bit and current-date updates, including execution-order failures."""
from collections.abc import Mapping
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
from itertools import permutations
import time

from bson import BSON, Decimal128, Int64, ObjectId, Regex, Timestamp
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from update_cases import outcome


def field_update_cases(addresses, client):
    cases = []
    def add(rows, update, query=None, **options):
        cases.append((rows, [{'q': {} if query is None else query, 'u': update, **options}], True))

    rows = [{'_id': 1}, {'_id': 1, 'a': 2, 'b': 3, 'last': 4},
            {'_id': 1, 'a': {'x': 2, 'y': 3}, 'b': {'y': 4}},
            {'_id': 1, 'a': [1, {'x': 2}], 'b': [3]}, {'_id': 1, 'a': None},
            {'_id': 1, 'a': [], 'b': {}}, {'_id': 1, '$bad': 4, 'a': 4},
            {'_id': 1, '$ref': 'c', '$id': 1, 'a': 1},
            {'_id': 1, 'a': Regex('a', 'im'), 'b': Int64(2)}]
    sources = ['a', 'a.x', 'a.0', 'a.1.x', 'a.0.x', 'a.9.x', 'a.01.x',
               'a.1.missing', 'a.4294967296', 'a.x.y', 'missing', '_id', '$bad', '$id']
    targets = ['b', 'b.y', 'b.0', 'a', 'a.x', 'a.x.z', '_id', '_id.x', '$bad', '$id', '$ref', '$db']
    for row in rows:
        for source in sources:
            for target in targets:
                add([row], {'$rename': {source: target}})
    for source, target in [('', 'b'), ('a', ''), ('a..x', 'b'), ('a', 'b..x'),
                           ('a.$', 'b'), ('a', 'b.$'), ('a.$[]', 'b'), ('a', 'b.$[x]'),
                           ('a', 'b\x00x'), ('a', None), ('a', 2), ('a', {}), ('a', [])]:
        for source_rows in [[], [{'_id': 1, 'a': [1, 2]}]]:
            add(source_rows, {'$rename': {source: target}})
    for source in ['', 'a', 'a..x', '$.a', 'a.$', 'a.$[]', 'a.$[x]', '_id', '$bad', 'a.0',
                   '$[].a', 'a.$.$', 'a.$[x', 'a.$[]x', 'a..$']:
        for target in [None, 2, {}, '', 'a', 'a.x', 'a..x', 'a.$', 'a.$[]', 'b\x00x', 'b',
                       'a..b\x00', 'b.$[x', 'b.$[]x']:
            add([], {'$rename': {source: target}})
    for update in [{'$rename': {}}, {'$rename': []},
                   {'$rename': {'a': 'z', 'b': 'y'}}, {'$rename': {'b': 'y', 'a': 'z'}},
                   {'$rename': {'a': 'b', 'b': 'c'}}, {'$rename': {'a.x': 'b', 'a.y': 'c'}},
                   {'$rename': {'a': 'b'}, '$set': {'a': 1}},
                   {'$set': {'b': 1}, '$rename': {'a': 'b'}},
                   {'$rename': {'a.x': 'b.y'}, '$set': {'b.z': 1}},
                   {'$rename': {'a': 'x'}, '$set': {'b.$': 1, 'x': 2}}]:
        for row in rows:
            add([row], update)
    for target in ['_id', '$bad', '$id', '$ref', '$db', 'b']:
        for value in [1, 'c', Int64(1), Decimal128('1.00')]:
            add([{'_id': 1, 'a': value, target: value}], {'$rename': {'a': target}})
    for query in [{'a': 1}, {'_id': 1, 'a': 1}, {}]:
        add([], {'$rename': {'a': '_id'}}, query, upsert=True)

    missing = object()
    integers = [0, 1, -1, 2147483647, -2147483648, Int64(0), Int64(1),
                Int64(9223372036854775807), Int64(-9223372036854775808)]
    for old in [missing, None, True, 1.0, Decimal128('1'), [], {}] + integers:
        source = [{'_id': 1, **({} if old is missing else {'a': old})}]
        for operation in ['and', 'or', 'xor']:
            for operand in integers + [None, True, 1.0, Decimal128('1'), [], {}]:
                add(source, {'$bit': {'a': {operation: operand}}})
        for order in permutations([('and', Int64(3)), ('or', 4), ('xor', -1)]):
            add(source, {'$bit': {'a': dict(order)}})
        for operand in [{}, [], 1, None, {'not': 3}, {'and': 1, 'wrong': 1}]:
            add(source, {'$bit': {'a': operand}})

    date_operands = [True, False, 1, None, 'date', {}, [], {'$type': 'date'},
                     {'$type': 'timestamp'}, {'$type': 'Date'}, {'$type': 1},
                     {'x': 1}, {'$type': 'date', 'x': 1}]
    paths = ['a', 'a.x', 'a.0', 'a.1.x', 'a.5', 'a.5.x', '_id', '_id.x', '$bad', '$id']
    for row in rows[:6]:
        for path in paths:
            for operand in date_operands:
                add([row], {'$currentDate': {path: operand}})
            add([row], {'$bit': {path: {'or': Int64(1)}}})
    for operand in date_operands:
        add([], {'$currentDate': {'a': operand}})
        add([], {'$currentDate': {'a': operand}}, {'_id': 1}, upsert=True)
    for update in [{'$currentDate': {}}, {'$bit': {}}, {'$currentDate': []}, {'$bit': []},
                   {'$currentDate': {'a': True, 'a.x': True}},
                   {'$bit': {'a': {'or': 1}}, '$set': {'a': 1}},
                   {'$currentDate': {'_id': {'$type': 'timestamp'}}},
                   {'$currentDate': {'_id': True}}]:
        add([], update, upsert=True)
    for operator, value in [('$bit', {'xor': 3}), ('$currentDate', True),
                            ('$currentDate', {'$type': 'timestamp'})]:
        add([{'_id': 1, 'a': [1, 2]}], {operator: {'a.$': value}}, {'a': 2})
        add([], {operator: {'a': value}}, {'_id': 1, 'a': Int64(2)}, upsert=True)
    # Per-field validation must fail before later mutations execute. Successful
    # documents before a multi-update failure remain committed.
    updates = [{'$set': {'_id': 9, 'z.x': 2}}, {'$set': {'$bad': 1, 'z.x': 2}},
               {'$currentDate': {'a': {'$type': 'timestamp'}}, '$set': {'z.x': 2}},
               {'$currentDate': {'z': {'$type': 'timestamp'}}, '$set': {'a.x': 2}},
               {'$rename': {'a': 'b'}}, {'$rename': {'_id': '$bad'}},
               {'$bit': {'a': {'xor': 1}}}, {'$currentDate': {'z.x': True}}]
    for update in updates:
        for ordered in [False, True]:
            cases.append(([{'_id': 1}, {'_id': 2, 'a': 1, 'z': 1}, {'_id': 3}],
                          [{'q': {}, 'u': update, 'multi': True},
                           {'q': {}, 'u': {'$set': {'after': 1}}, 'multi': True}], ordered))

    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            database = connection.field_update_compatibility
            raw_rows = database.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            actual = []
            differences = []
            for index, (source, statements, ordered) in enumerate(cases):
                database.rows.delete_many({})
                if source:
                    database.rows.insert_many(source)
                before = time.time_ns() // 1_000_000
                reply = outcome(database, {'update': 'rows', 'updates': statements, 'ordered': ordered})
                after = time.time_ns() // 1_000_000
                stored = list(raw_rows.find({}).sort('_id'))
                generated = {entry['_id'] for entry in reply.get('upserted', [])
                             if isinstance(entry['_id'], ObjectId)} if isinstance(reply, dict) else set()
                timestamps = set()
                def collect(value):
                    if isinstance(value, Timestamp) and before // 1000 <= value.time <= after // 1000:
                        timestamps.add(value)
                    elif isinstance(value, Mapping):
                        for child in value.values(): collect(child)
                    elif isinstance(value, list):
                        for child in value: collect(child)
                for row in stored: collect(row)
                ranks = {value: Timestamp(1, rank + 1) for rank, value in enumerate(sorted(timestamps))}
                def normalize(value):
                    if isinstance(value, ObjectId) and value in generated:
                        return 'generated_object_id'
                    if isinstance(value, Timestamp) and value in ranks:
                        return ranks[value]
                    if isinstance(value, datetime):
                        millis = round(value.replace(tzinfo=timezone.utc).timestamp() * 1000)
                        if before - 1 <= millis <= after + 1:
                            return datetime(1970, 1, 1)
                    if isinstance(value, Mapping):
                        changed = {key: normalize(child) for key, child in value.items()}
                        return value if all(changed[key] is child for key, child in value.items()) else changed
                    if isinstance(value, list):
                        return [normalize(child) for child in value]
                    return value
                reply = normalize(reply)
                stored = [normalize(row) for row in stored]
                result = (reply, [row.raw if isinstance(row, RawBSONDocument) else BSON.encode(row) for row in stored])
                if expected is not None:
                    if result != expected[index]:
                        differences.append((index, source, statements, ordered, result, expected[index]))
                actual.append(result)
            assert not differences, (len(differences), differences[:10])
            expected = actual
    return len(cases) + clock_cases(addresses, client)


def clock_cases(addresses, client):
    failures = [
        ({'q': {'_id': 2}, 'u': {'$currentDate': {'a': {'$type': 'timestamp'}}}}, 0),
        ({'q': {}, 'u': {'$currentDate': {'a': {'$type': 'bad'}}}}, 0),
        ({'q': {}, 'u': {'$currentDate': {'a': {'$type': 'timestamp'}}, '$set': {'z.x': 1}}}, 1),
        ({'q': {}, 'u': {'$currentDate': {'z': {'$type': 'timestamp'}}, '$set': {'a.x': 1}}}, 0),
        ({'q': {}, 'u': {'$currentDate': {'a': {'$type': 'timestamp'}}, '$set': {'_id': 2}}}, 0),
        ({'q': {}, 'u': {'$currentDate': {'_id': {'$type': 'timestamp'}}}}, 1),
        ({'q': {}, 'u': {'$currentDate': {'a': {'$type': 'timestamp'}}, '$set': {'$bad': 1}}}, 0),
        ({'q': {}, 'u': {'$currentDate': {'0': {'$type': 'timestamp'}}, '$set': {'_id': 2, 'z.x': 1}}}, 1),
    ]
    failures += [({'q': {}, 'u': {'$currentDate': {path: {'$type': 'timestamp'}}}}, 1)
                 for path in ['a.x', 'a.1500001', 'a.4294967296']]
    failures.append(({'q': {}, 'u': {'$currentDate': {'a.$': {'$type': 'timestamp'}}}}, 0))
    originals = [{'_id': 1, 'a': value, 'z': 1} for value in [1, [], None]]
    for address in addresses:
        with client(address) as connection, client(address) as other:
            database = connection.update_clock
            database.clock.insert_one({'_id': 1})
            def tick():
                other.update_clock.clock.update_one({}, {'$currentDate': {'t': {'$type': 'timestamp'}}})
                return database.clock.find_one({})['t']
            for original in originals:
                for statement, consumed in failures:
                    for attempt in range(4):
                        database.rows.delete_many({})
                        database.rows.insert_one(original)
                        before = tick()
                        outcome(database, {'update': 'rows', 'updates': [statement]})
                        after = tick()
                        assert database.rows.find_one({}) == original
                        if before.time == after.time:
                            assert after.inc - before.inc - 1 == consumed, (statement, before, after, consumed)
                            break
                    else:
                        raise AssertionError('could not sample timestamp consumption within one second')
            database.parallel.insert_many([{'_id': index} for index in range(8)])
            def write(index):
                with client(address) as worker:
                    reply = worker.update_clock.parallel.update_one({'_id': index}, {
                        '$currentDate': {'z': {'$type': 'timestamp'}, 'a': {'$type': 'timestamp'}, 'date': False}})
                    assert reply.modified_count == 1
            with ThreadPoolExecutor(max_workers=8) as pool:
                list(pool.map(write, range(8)))
            stamps = []
            for row in database.parallel.find({}):
                assert row['a'] < row['z']
                assert isinstance(row['date'], datetime)
                stamps.extend([row['a'], row['z']])
            assert len(set(stamps)) == 16
    return len(failures) * len(originals) + 1
