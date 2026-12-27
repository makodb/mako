"""Explicit binary collation requests and validation phases.

Parser failures compare code/name; exact IDL and planner diagnostic text remains
tracked separately. Successful reads compare BSON rows and cursor lifetimes.
"""
from itertools import product
from bson import Decimal128, Int64, Regex
from pymongo.errors import OperationFailure
from aggregate_cases import compare
from automatic_sort_cases import opening
from find_error_cases import trace

options = [None, False, 1, 'simple', [], {}, {'locale': 'simple'}, {'locale': ''}, {'locale': None}, {'locale': 1}, {'locale': 'simple', 'bad': 1}]
options += [{'locale': 'simple', field: value} for field, values in {
 'strength': [None, -1, 0, 1, 5, 6, 1.5, Decimal128('1.5'), '1', True],
 'caseLevel': [None, False, True, 1], 'caseFirst': [None, 'off', 'upper', 'lower', 'bad', 1],
 'numericOrdering': [None, False, True, 1], 'alternate': [None, 'shifted', 'non-ignorable', 'bad'],
 'maxVariable': [None, 'punct', 'space', 'bad'], 'normalization': [None, False, True, 1],
 'backwards': [None, False, True, 1], 'version': [None, '', '1', 1]
}.items() for value in values]

options += [{'locale': 'simple', 'strength': value} for value in [
    -0.5, -0.9, 5.1, 5.9, float('nan'), float('inf'), float('-inf'),
    2**31, Int64(2**63-1), Decimal128('-0.9'), Decimal128('5.9'),
    Decimal128('NaN'), Decimal128('Infinity'), Decimal128('2147483648')]]


def observe(db, command):
    try:
        result = db.command(command)
    except OperationFailure as error:
        return {'code': error.code, 'codeName': error.details.get('codeName')}
    if 'cursor' in result:
        assert result['cursor']['id'] == 0
    return result


def read_collation_parser(addresses, client):
    commands = []
    for kind, name, option in product(['find', 'aggregate', 'count'], ['rows', 'missing'], options):
        command = {kind: name, 'collation': option}
        if kind == 'aggregate': command.update(pipeline=[], cursor={})
        commands.append(command)
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.read_collation_parser; connection.drop_database(db.name)
            db.rows.insert_one({'_id': 1, 'a': 'a'})
            actual = [observe(db, command) for command in commands]
            compare(actual, expected, commands); expected = actual
            connection.drop_database(db.name)
    return len(commands)


def read_collation_phases(addresses, client):
    commands=[]
    for kind, option, bad, reversed_fields in product(['find','aggregate'],
            [1, {'locale':1}, {'locale':'simple','bad':1}],
            ['query','sort','projection','let','hint','batchSize','binding'], [False,True]):
        command = {kind:'rows', 'collation': option}
        if kind=='find':
            command.update({{'query':'filter','binding':'let'}.get(bad,bad):
                {'$bad':1} if bad=='query' else {'x':{'$divide':[1,0]}} if bad=='binding' else 1})
            if bad=='batchSize': command[bad]=-1
        else:
            command.update(pipeline=[],cursor={})
            if bad in ['query','sort','projection']:
                stage={'query':'$match','sort':'$sort','projection':'$project'}[bad]
                command['pipeline']=[{stage:{'$bad':1} if bad=='query' else 1}]
            elif bad=='batchSize': command['cursor']={'batchSize':-1}
            elif bad=='binding': command['let']={'x':{'$divide':[1,0]}}
            else: command[bad]=1
        if reversed_fields:
            command={kind:'rows', **dict(reversed(list(command.items())[1:]))}
        commands.append(command)
    expected=None
    for address in reversed(addresses):
        with client(address) as connection:
            db=connection.read_collation_phases; connection.drop_database(db.name)
            db.rows.insert_one({'_id':1})
            actual=[observe(db,command) for command in commands]
            compare(actual,expected,commands); expected=actual
            connection.drop_database(db.name)
    return len(commands)


def read_collation_binary(addresses, client):
    specifications=[{}, {'locale':'simple'}, {'locale':'simple','strength':1,'caseLevel':True,
        'numericOrdering':True,'normalization':True,'alternate':'shifted','backwards':True}]
    queries=[{}, {'k':'a'}, {'k':{'$gte':'a'}}, {'k':{'$in':['A','a','é']}},
             {'k':Regex('^a','i')}, {'$expr':{'$eq':['$k','a']}}]
    cases=list(product(['find','aggregate'], ['rows','empty','missing'], range(3), range(len(queries)),
                       [None,'candidate',{'$natural':1}], [0,1,101]))
    expected=None
    for address in reversed(addresses):
        with client(address) as connection:
            db=connection.read_collation_binary; connection.drop_database(db.name)
            db.rows.insert_many([{'_id':i,'k':value,'v':i} for i,value in enumerate([
                '', 'A','a','a2','a10','e\u0301','é','ß','ss','中'])])
            db.rows.create_index('k',name='candidate'); db.create_collection('empty')
            db.empty.create_index('k',name='candidate')
            actual=[]
            for kind,name,spec,query,hint,batch in cases:
                command=opening(kind,queries[query],{'k':1,'_id':1},{'_id':1,'k':1,'v':1},batch,hint=hint)
                command[kind]=name; command['collation']=specifications[spec]
                actual.append(trace(db,command))
            compare(actual,expected,cases); expected=actual
            connection.drop_database(db.name)
    return len(cases)
