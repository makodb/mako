"""Arithmetic, min/max, numeric representation and atomic update failures."""
import random
import struct
import math
from bson import BSON, Binary, Decimal128, Int64, MaxKey, MinKey, Regex, Timestamp
from update_cases import outcome


def decimal_bits(high, low=0):
    return Decimal128.from_bid(low.to_bytes(8, 'little') + high.to_bytes(8, 'little'))


def arithmetic_cases(addresses, client):
    missing = object()
    numbers = [0, 1, -1, 2147483647, -2147483648, 46341, Int64(0), Int64(1),
               Int64(9223372036854775807), Int64(-9223372036854775808),
               0.0, -0.0, 0.1, 1.1, 1.2345678901234567, 5e-324,
               float('inf'), float('-inf'), float('nan')]
    numbers += [Decimal128(s) for s in ['0', '-0.00', '1.00', '0.1', '1E-6176',
                '9.999999999999999999999999999999999E+6144', '1E+34',
                '0.9999999999999999999999999999999999', 'NaN', '-NaN', 'sNaN',
                'Infinity', '-Infinity']]
    # BSON permits noncanonical finite coefficients and NaN payloads. Arithmetic
    # must interpret these values while retaining untouched representations.
    numbers += [decimal_bits(high, low) for high, low in [
        (0x7c00000000000000, 7), (0xfe00000000000000, 8),
        (0x7fffffffffffffff, 2**64-1), (0x3041ffffffffffff, 2**64-1),
        (0x6c10000000000000, 3), (0x7800000000000000, 15)]]
    numbers += [struct.unpack('<d', bits.to_bytes(8, 'little'))[0]
                for bits in [0x7ff0000000000007, 0xfff8000000000008]]
    cases = []
    for operator in ['$inc', '$mul']:
        for left in [missing, None, True, 'bad', [], {}] + numbers:
            for right in [None, False, 'bad', [], {}] + numbers:
                cases.append(({} if left is missing else {'v': left}, {operator: {'v': right}}))
    values = [None, False, True, 0, Int64(1), 1.0, Decimal128('1.00'),
              float('nan'), Decimal128('NaN'), 'a', 'z', {}, {'x': 1}, {'x': 1.0},
              [], [1], [1, 2], [2, 1], Binary(b'a'), Regex('a', 'i'),
              Timestamp(1, 2), MinKey(), MaxKey()]
    for operator in ['$min', '$max']:
        for left in [missing] + values:
            for right in values:
                cases.append(({} if left is missing else {'v': left}, {operator: {'v': right}}))
    # Deterministic samples stress exponent alignment, precision loss, overflow
    # and subnormal rounding. No expected result comes from our implementation.
    rng = random.Random(0x80038)
    def random_decimal():
        digits = rng.randrange(1, 35)
        coefficient = rng.randrange(1, 10**digits)
        exponent = rng.choice([-6176, -6175, -50, -34, -1, 0, 1, 34, 50, 6110, 6111])
        sign = '-' if rng.randrange(2) else ''
        return Decimal128(f'{sign}{coefficient}E{exponent}')
    pairs = [(random_decimal(), random_decimal()) for _ in range(200)]
    pairs += [(struct.unpack('<d', rng.getrandbits(64).to_bytes(8, 'little'))[0], random_decimal())
              for _ in range(100)]
    for _ in range(40):
        nan_bits = 0x7ff0000000000000 | rng.getrandbits(52) | (rng.randrange(2) << 63)
        double_nan = struct.unpack('<d', nan_bits.to_bytes(8, 'little'))[0]
        decimal_nan = Decimal128.from_bid(((31 << 122) | (rng.randrange(2) << 127)
                                           | rng.getrandbits(122)).to_bytes(16, 'little'))
        pairs.extend([(double_nan, decimal_nan), (decimal_nan, double_nan)])
    for exponent in [-308, -100, -15, -1, 0, 1, 15, 100, 308]:
        value = 10.0**exponent
        for value in [math.nextafter(value, 0), value, math.nextafter(value, math.inf)]:
            pairs.extend([(value, Decimal128('0')), (-value, Decimal128('1'))])
    for left, right in [('1E-6176', '0.5'), ('3E-6176', '0.5'),
                        ('-1E-6176', '0.5'), ('1E+34', '5'), ('1E+34', '-5'),
                        ('1.000000000000000000000000000000001E+34', '5'),
                        ('9.999999999999999999999999999999999', '0.0000000000000000000000000000000005')]:
        pairs.append((Decimal128(left), Decimal128(right)))
    for left, right in pairs:
        for operator in ['$inc', '$mul']:
            cases.append(({'v': left}, {operator: {'v': right}}))
    for row in [{}, {'a': None}, {'a': 2}, {'a': []}, {'a': [1, None, {'b': 2}]}]:
        for path in ['a', 'a.b', 'a.0', 'a.2.b', 'a.5', 'a.5.b']:
            for operator in ['$inc', '$mul', '$min', '$max']:
                cases.append((row, {operator: {path: 2}}))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            database = connection.arithmetic_compatibility
            # Fixture loading is not a bulk-write throughput test. Bound each
            # setup request while retaining the normal timeout for every update.
            for start in range(0, len(cases), 250):
                database.rows.insert_many([{'_id': index, **cases[index][0]}
                                           for index in range(start, min(start + 250, len(cases)))])
            replies = []
            for index, (_, update) in enumerate(cases):
                reply = outcome(database, {'update': 'rows', 'updates': [{'q': {'_id': index}, 'u': update}]})
                if expected is not None:
                    assert reply == expected[0][index], (index, cases[index], reply, expected[0][index])
                replies.append(reply)
            stored = {row['_id']: BSON.encode(row) for row in database.rows.find({})}
            if expected is not None:
                assert stored.keys() == expected[1].keys()
                differences = [(index, cases[index], row.hex(), expected[1][index].hex())
                               for index, row in stored.items() if row != expected[1][index]]
                assert not differences, (len(differences), differences[:8])
            expected = (replies, stored)
    # Separate cases verify immutable/dollar fields, parse errors without
    # matches, upsert seeding, positional paths and partial multi-update failures.
    special = []
    for name in ['_id', '$bad', '$id', 'a']:
        for number in [float('nan'), Decimal128('NaN'), -0.0, Decimal128('-0.00')]:
            special.append(([{'_id': 1, name: number}], [{'q': {}, 'u': {'$inc': {name: 0}}}]))
    for operator in ['$inc', '$mul', '$min', '$max']:
        special += [([], [{'q': {}, 'u': {operator: {'v': None}}}]),
                    ([], [{'q': {'_id': 1, 'v': Decimal128('2.00')}, 'u': {operator: {'v': 3}}, 'upsert': True}]),
                    ([{'_id': 1, 'a': [1, 2]}], [{'q': {'a': 2}, 'u': {operator: {'a.$': 3}}}]),
                    ([{'_id': 1, 'v': 1}, {'_id': 2, 'v': None}, {'_id': 3}],
                     [{'q': {}, 'u': {operator: {'v': 1}}, 'multi': True}]),
                    ([{'_id': 1, 'a': 0, 'z': 'bad'}], [{'q': {}, 'u': {operator: {'a': 1, 'z': 1}}}]),
                    ([{'_id': 1, 'a': 1}], [{'q': {}, 'u': {operator: {'a': 1}, '$set': {'a': 2}}}])]
    special_expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            database = connection.arithmetic_special
            actual = []
            for index, (rows, statements) in enumerate(special):
                database.rows.delete_many({})
                if rows:
                    database.rows.insert_many(rows)
                reply = outcome(database, {'update': 'rows', 'updates': statements})
                stored = [BSON.encode(row) for row in database.rows.find({}).sort('_id')]
                result = (reply, stored)
                if special_expected is not None:
                    assert result == special_expected[index], (index, rows, statements, result, special_expected[index])
                actual.append(result)
            special_expected = actual
    return len(cases) + len(special)
