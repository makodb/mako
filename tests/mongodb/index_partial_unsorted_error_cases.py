"""Unsorted ordinary and partial index reads preserve expression error timing."""
from itertools import product
from bson import BSON
from find_error_cases import trace

def scenarios():
    return product(['find','aggregate'],[False,True],['query','projection'],[0,1,101],[1,7,12],[False,True])

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.index_partial_unsorted_error_probe
        for kind,multikey,mode,batch,bad,partial in scenarios():
            connection.drop_database(db.name)
            documents=[{'_id':13-i,'k':[i,i+100] if multikey else i,'n':int(i!=bad)} for i in reversed(range(1,13))]
            documents.append({'_id':0,'n':0})
            db.rows.insert_many(documents)
            spec={'key':{'k':1},'name':'candidate'}
            if partial:spec['partialFilterExpression']={'k':{'$exists':True}}
            assert db.command({'createIndexes':'rows','indexes':[spec]})['ok']==1
            expression={'$divide':[1,'$n']};query={'k':{'$gte':1}}
            if mode=='query':query={'$and':[query,{'$expr':{'$gt':[expression,0]}}]}
            projection={'_id':1,**({'r':expression} if mode=='projection' else {})}
            if kind=='find':command={'find':'rows','filter':query,'projection':projection,'batchSize':batch}
            else:command={'aggregate':'rows','pipeline':[{'$match':query},{'$project':projection}],'cursor':{'batchSize':batch}}
            observed=trace(db,command)
            rows.append({'case':[kind,multikey,mode,batch,bad,partial],
                         'documents':[BSON.encode(d).hex() for d in documents],
                         'index':BSON.encode(spec).hex(),'command':BSON.encode(command).hex(),
                         'trace':[BSON.encode(reply).hex() for reply in observed]})
        connection.drop_database(db.name)
    return rows

def normalized(rows):return [row['trace'] for row in rows]

def index_partial_unsorted_errors(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[r['case'] for r,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
