"""Blocking find sort plans, counters and errors for explain."""
from itertools import product
from bson import BSON

def requests():
    predicates=[{}, {'a':1}, {'_id':{'$gte':5,'$lt':30}},
                {'a':{'$in':[]}}, {'$expr':{'$gt':['$a',1]}}]
    sorts=[{'a':1},{'a':-1},{'a':1,'_id':-1},{'items':1},{'_id':-1}]
    options=[{}, {'skip':2}, {'limit':3}, {'skip':2,'limit':3},
             {'projection':{'_id':0,'a':1}},
             {'skip':2,'limit':3,'projection':{'_id':0,'a':1}},
             {'projection':{'answer':{'$add':['$a',1]}}}]
    for collection, level, (fi, predicate), sort, option in product(
            ['missing','empty','rows'], ['queryPlanner','executionStats','allPlansExecution'],
            enumerate(predicates), sorts, options):
        command={'explain':{'find':collection,'filter':predicate,'hint':{'$natural':1},
                            'sort':sort,**option},'verbosity':level}
        yield ['sort',collection,level,fi,repr(sort),repr(option)],command
    errors=[{'filter':{'$expr':{'$divide':[1,{'$subtract':['$_id',5]}]}}},
            # A unique tie-breaker makes the number of rows before this failure
            # deterministic across different sorting implementations.
            {'sort':{'a':1,'_id':1},'projection':{'answer':{'$divide':[1,{'$subtract':['$_id',5]}]}}},
            {'sort':{'items':1,'obj.x':1}},
            {'sort':{f'f{i}':1 for i in range(33)}}]
    for collection,level,option,limit in product(['missing','empty','rows'],
            ['queryPlanner','executionStats','allPlansExecution'],errors,[{}, {'skip':2,'limit':3}]):
        yield ['error',collection,level,repr(option),repr(limit)],{
            'explain':{'find':collection,'hint':{'$natural':1},'sort':{'a':1},**option,**limit},'verbosity':level}

def setup(db):
    db.create_collection('empty')
    db.rows.insert_many([{'_id':i,'a':i%4,'items':[i%4,2],'obj':[{'x':i%2}]} for i in range(233)])


def observe(rows, reference):pass


def explain_sort(addresses, client):
    return check(addresses,client,list(requests()),observe)


def check(addresses, client, cases, observer, prepare=setup):
    from bulk_write_cases import raw_command
    from explain_cases import normalized
    expected=None
    for address in reversed(addresses):
        rows=[]
        with client(address) as connection:
            connection.drop_database('explain_checks');db=connection.explain_checks;prepare(db)
            before=[BSON.encode(row).hex() for row in db.rows.find({}).sort('_id')]
            try:
                for case,command in cases:
                    row={'case':case,'command':BSON.encode(command).hex()};rows.append(row)
                    reply=raw_command(address,db.name,command)
                    row['reply']=reply.raw.hex();row['normalized']=normalized(reply.raw,command)
            finally:observer(rows,expected is None)
            actual=[row['normalized'] for row in rows]
            after=[BSON.encode(row).hex() for row in db.rows.find({}).sort('_id')]
            assert before==after and sorted(db.list_collection_names())==['empty','rows']
            if expected is not None:
                differences=[(cases[i][0],left,right) for i,(left,right) in enumerate(zip(actual,expected,strict=True)) if left!=right]
                assert not differences,(len(differences),differences[:15])
            expected=actual
            connection.drop_database(db.name)
    return len(cases)
