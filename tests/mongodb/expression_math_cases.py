"""Numeric promotion, date rounding and arithmetic execution against MongoDB 8.0."""
from itertools import product
import struct

from bson import BSON, Decimal128, Int64
from bson.datetime_ms import DatetimeMS
from bson.codec_options import DatetimeConversion
from pymongo.server_api import ServerApi

from aggregate_cases import compare
from expression_quantile_cases import read_expression
from group_n_cases import traced

OPERATORS=['$add','$multiply']
PARSER_OPERANDS=[None,True,0,1.5,'x',[],[1],[1,2],{}, {'x':1}, '$v','$missing','$$REMOVE','$$UNKNOWN','$',{'$literal':[1,2]}, {'$size':1},{'$bad':1},[1,{'$size':1}],[{'$bad':1},{'$size':1}],[{'$size':1},{'$bad':1}], [None,True],[True,None],[None,{'$size':'$v'}],[{'$size':'$v'},None], [None,'$v',True],[True,'$v',None]]
sequences=[[0],[-0.],[1,2],[1e16,1,-1e16],[Int64(2**63-1),1],[Int64(2**63-1),1,-1],[2147483647,1], [2147483647,1,-1],[2**30,2**30,8],[Int64(2**53+1),Int64(3),1.], [Int64(2**53+1),Int64(3),Decimal128('1')], [1.,Decimal128('1.00')], [Decimal128('1.00'),1.], [float('nan'),-float('nan')],[-float('nan'),float('nan')],[float('inf'),float('-inf')], [Decimal128('NaN'),Decimal128('-NaN')], [Decimal128('1E+6144'),Decimal128('1E+6144')], [Decimal128('1E-6176'),Decimal128('.5')]]
for value in [0.,-0.,.49,.5,.51,1.5,2.5,-.49,-.5,-1.5,-2.5,Decimal128('.5'),Decimal128('1.5'),Decimal128('2.5'),Decimal128('-.5'),Decimal128('-1.5'),Decimal128('-2.5'),Decimal128('NaN'),float('nan'),float('inf'),Int64(2**63-1),Int64(-2**63)]:
 for date in [DatetimeMS(0),DatetimeMS(2**63-1),DatetimeMS(-2**63)]:
  sequences.extend([[date,value],[value,date],[date,value,value],[value,value,date]])
sequences += [[DatetimeMS(0),DatetimeMS(1)], [DatetimeMS(0),None,DatetimeMS(1)], [DatetimeMS(0),DatetimeMS(1),None]]


class DateDatabase:
    """Command replies need explicit date options, including cursor batches."""
    def __init__(self, database):
        self.database = database

    def __getattr__(self, name):
        return getattr(self.database, name)

    def command(self, *args, **kwargs):
        return self.database.command(*args, codec_options=self.database.codec_options, **kwargs)


def expression_math_parser(addresses, client):
    cases = list(product(OPERATORS, PARSER_OPERANDS, ['aggregate', 'projection', 'query'],
                         ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.expression_math_parser
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': 2}); db.create_collection('empty')
            actual = [read_expression(db, {op: operand}, mode, collection, batch)
                      for op, operand, mode, collection, batch in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_math_values(addresses, client):
    cases = list(product(range(len(sequences)), OPERATORS, [True, False], ['aggregate', 'projection']))
    expected = None
    for address in reversed(addresses):
        with client(address, datetime_conversion=DatetimeConversion.DATETIME_AUTO) as connection:
            db = DateDatabase(connection.expression_math_values)
            connection.drop_database(db.name)
            actual, previous = [], None
            for index, op, literal, mode in cases:
                seq = sequences[index]
                if index != previous:
                    db.rows.delete_many({})
                    db.rows.insert_one({'_id': 0, **{f'x{i}': value for i, value in enumerate(seq)}})
                    previous = index
                expr = {op: seq if literal else [f'$x{i}' for i in range(len(seq))]}
                actual.append(read_expression(db, expr, mode))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def group_math(db, expr, classic, where):
    group = ({'_id': expr, 'r': {'$sum': 1}} if where == 'key' else
             {'_id': None, 'r': {'$sum': expr}} if where == 'sum' else
             {'_id': {'v': '$v'}, 'r': {'$firstN': {'n': expr, 'input': '$v'}}} if where == 'n' else
             {'_id': None, 'r': {'$first': expr}})
    pipeline = ([{'$set': {'unused': 1}}] if classic else []) + [{'$group': group}]
    return traced(db, pipeline)


def expression_math_groups(addresses, client):
    values = [None, True, 1, 1., 'x', [], [1], {}, DatetimeMS(0)]
    operands = ['$v', ['$v', 1], ['$v', None], [None, '$v'], ['$v', True], [True, '$v']]
    cases = list(product(range(len(values)), OPERATORS, operands, [False, True], ['key', 'sum', 'n']))
    expected = None
    for address in reversed(addresses):
        with client(address, datetime_conversion=DatetimeConversion.DATETIME_AUTO) as connection:
            db = DateDatabase(connection.expression_math_groups)
            connection.drop_database(db.name)
            actual, previous = [], None
            for index, op, operand, classic, where in cases:
                if index != previous:
                    db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'v': values[index]})
                    previous = index
                actual.append(group_math(db, {op: operand}, classic, where))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_math_group_values(addresses, client):
    cases = list(product(range(len(sequences)), OPERATORS, [False, True], ['key', 'first']))
    expected = None
    for address in reversed(addresses):
        with client(address, datetime_conversion=DatetimeConversion.DATETIME_AUTO) as connection:
            db = DateDatabase(connection.expression_math_group_values)
            connection.drop_database(db.name)
            actual, previous = [], None
            for index, op, classic, where in cases:
                seq = sequences[index]
                if index != previous:
                    db.rows.delete_many({})
                    db.rows.insert_one({'_id': 0, **{f'x{i}': value for i, value in enumerate(seq)}})
                    previous = index
                actual.append(group_math(db, {op: [f'$x{i}' for i in range(len(seq))]}, classic, where))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_math_group_order(addresses, client):
    values = [None, True, 1, 1.5, 'x', DatetimeMS(0)]
    cases = []
    for index, op in product(range(len(values)), OPERATORS):
        bad = {op: [True, '$v']}
        operands = [[None, bad], [bad, None], ['$v', bad], [bad, '$v'], [bad, bad],
                    [None, '$v', True], [True, '$v', None]]
        for count in [99, 100, 101, 128]:
            operands.extend([['$v']*count, [None]+['$v']*(count-1), ['$v']*(count-1)+[None]])
        cases += [(index, {op: operand}, classic) for operand, classic in product(operands, [False, True])]
    expected = None
    for address in reversed(addresses):
        with client(address, datetime_conversion=DatetimeConversion.DATETIME_AUTO) as connection:
            db = DateDatabase(connection.expression_math_group_order)
            connection.drop_database(db.name)
            actual, previous = [], None
            for index, expr, classic in cases:
                if index != previous:
                    db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'v': values[index]})
                    previous = index
                actual.append(group_math(db, expr, classic, 'key'))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_math_optimization(addresses, client):
    expressions = []
    for op in OPERATORS:
        for operand in [[1, 2, '$v'], ['$v', 1, 2], [1, '$v', 2],
                        [1e16, 1., '$v', -1e16], ['$v', 1e16, 1., -1e16],
                        [Int64(2**63-1), 1, '$v', -1],
                        [{op: ['$v', 1]}, 2], [1, {op: ['$v', 2]}],
                        [{op: [1e16, 1.]}, '$v', -1e16],
                        [None, {'$size': '$v'}], [{'$size': '$v'}, None],
                        [True, '$v', None], [None, '$v', True],
                        [True, None, '$v'], [None, True, '$v']]:
            value = {op: operand}
            expressions += [value, {'$cond': [True, 1, value]}, {'$ifNull': [1, value]}]
    cases = list(product(expressions, ['aggregate', 'projection', 'query'],
                         ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_math_optimization
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': 1}); db.create_collection('empty')
            actual = [read_expression(db, expr, mode, collection, batch)
                      for expr, mode, collection, batch in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_math_updates(addresses, client):
    expressions = [{op: value} for op, value in product(OPERATORS,
        ['$v', ['$a', '$b'], '$missing', '$$REMOVE', [None, {'$size': '$v'}],
         [{'$size': '$v'}, None], {'$size': 1}, [True, '$v', None],
         [1e16, '$v', -1e16], ['$v', 1e16, -1e16]])]
    cases = list(product(expressions, [False, True]))
    rows = [{'_id': 0, 'v': 3, 'a': 4, 'b': 8}, {'_id': 1, 'v': []}, {'_id': 2}]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_math_updates
            connection.drop_database(db.name)
            actual = []
            for expr, multi in cases:
                db.rows.delete_many({}); db.rows.insert_many(rows)
                pipeline = [{'$set': {'r': expr}}]
                reply = db.command({'update': 'rows', 'updates': [{'q': {}, 'u': pipeline, 'multi': multi}]})
                result = {**{key: reply[key] for key in ['n', 'nModified']},
                          'errors': [(e['index'], e['code']) for e in reply.get('writeErrors', [])]}
                reply = db.command({'update': 'missing', 'updates': [{'q': {}, 'u': pipeline}]})
                result['parseErrors'] = [(e['index'], e['code']) for e in reply.get('writeErrors', [])]
                actual.append((result, [BSON.encode(row).hex() for row in db.rows.find({}).sort('_id')]))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_math_composition(addresses, client):
    prefixes = [[], [{'$set': {'x': '$v'}}], [{'$project': {'x': '$v', 'v': 1}}],
                [{'$replaceWith': {'_id': '$_id', 'x': '$v', 'v': '$v'}}], [{'$unset': 'v'}]]
    cases = list(product(OPERATORS, prefixes, ['$v', '$x', ['$x'], ['$x', '$v']], [0, 1, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_math_composition
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': value, 'x': 7} for i, value in enumerate([0, 1, -1, None])])
            actual = []
            for op, prefix, operand, batch in cases:
                expr = {op: operand}
                pipeline = prefix + [{'$match': {'$expr': {'$ne': [expr, 0]}}},
                                     {'$project': {'_id': 1, 'r': expr}}, {'$sort': {'_id': 1}}]
                actual.append(traced(db, pipeline, batch=batch))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_math_variables(addresses, client):
    cases = []
    for op in OPERATORS:
        cases += [({op: ['$$x', 2]}, {'x': 3}),
                  ('$$r', {'x': 3, 'r': {op: ['$$x', 2]}}),
                  ('$$r', {'r': {op: [1, 2, 3]}}),
                  ('$$r', {'r': {op: [1, '$v']}}),
                  ({'$percentile': {'input': [0, 1], 'p': [{op: [0, 1]}], 'method': 'approximate'}}, {})]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_math_variables
            connection.drop_database(db.name); db.rows.insert_one({'_id': 0, 'v': 2})
            actual = [read_expression(db, expr, batch=1, **{'let': variables}) for expr, variables in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_math_nan_payloads(addresses, client):
    values = [struct.unpack('<d', struct.pack('<Q', (sign << 63) | 0x7ff0000000000000
               | (quiet << 51) | payload))[0]
              for sign, quiet, payload in product([0, 1], [0, 1], [1, 3, (1 << 51)-1])]
    cases = list(product(range(len(values)), range(len(values)), OPERATORS,
                         ['aggregate', 'group', 'classic']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_math_nan_payloads
            connection.drop_database(db.name)
            actual, previous = [], None
            for left, right, op, mode in cases:
                if (left, right) != previous:
                    db.rows.delete_many({})
                    db.rows.insert_one({'_id': 0, 'a': values[left], 'b': values[right]})
                    previous = (left, right)
                expr = {op: ['$a', '$b']}
                actual.append(read_expression(db, expr) if mode == 'aggregate'
                              else group_math(db, expr, mode == 'classic', 'first'))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)
