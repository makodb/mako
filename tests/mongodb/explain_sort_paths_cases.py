from itertools import product
from bson import BSON

def requests():
    projections=[{'a':1}, {'a.b':1}, {'a.0':1}, {'a.0.b':1}, {'a.b':0}, {'a.0':0}]
    for level,path,projection,options in product(['queryPlanner','executionStats','allPlansExecution'],
            ['a','a.b','a.0','a.0.b','a.01','a.1'],projections,[{}, {'limit':3}]):
        yield [level,path,repr(projection),repr(options)],{'explain':{'find':'rows',
            'sort':{path:1,'_id':1},'projection':projection,'hint':{'$natural':1},**options},'verbosity':level}

def setup(db):
    db.create_collection('empty')
    values=[None,1,{},[],[1,2],[{'b':2},{'b':1}],[{'b':[2,1]},{'b':[4]}],
            {'b':1,'0':2}, {'0':{'b':1},'b':2},[{'0':3},1],[[{'b':2}],[{'b':1}]]]
    db.rows.insert_many([{'_id':i,'a':value} for i,value in enumerate(values)])


def observe(rows,reference):pass


def explain_sort_paths(addresses,client):
    from explain_sort_cases import check
    from sort_cases import drain
    from pymongo.errors import OperationFailure
    cases=list(requests())
    count=check(addresses,client,cases,observe,setup)
    # Verify ordinary find results as well: moving projection must preserve
    # array traversal, sorting, deferred errors and cursor batches.
    queries=[command['explain'] for _,command in cases if command['verbosity']=='queryPlanner']
    expected=None
    for address in reversed(addresses):
        rows=[]
        with client(address) as connection:
            connection.drop_database('explain_sort_paths');db=connection.explain_sort_paths;setup(db)
            try:
                for command in queries:
                    command={**command,'batchSize':2}
                    row={'command':BSON.encode(command).hex()};rows.append(row)
                    try:row['result']=[BSON.encode(document).hex() for document in drain(db,command)]
                    except OperationFailure as error:
                        row['error']=BSON.encode(error.details).hex();row['result']={'code':error.code}
            finally:observe(rows,expected is None)
            actual=[row['result'] for row in rows]
            if expected is not None:
                differences=[(queries[i],left,right) for i,(left,right) in enumerate(zip(actual,expected,strict=True)) if left!=right]
                assert not differences,(len(differences),differences[:10])
            expected=actual;connection.drop_database(db.name)
    return count+len(queries)
