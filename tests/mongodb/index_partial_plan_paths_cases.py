"""Partial existence filters across dotted arrays, element matches and nulls."""
from itertools import product
from bson import BSON
from automatic_sparse_cases import PREDICATES
from automatic_sort_cases import opening
from find_error_cases import trace

def scenarios():
    return product(['find','aggregate'],[False,True],['flat','dotted','object','nested'],range(len(PREDICATES)),[None,'candidate'],[0,1])

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.index_partial_plan_paths_probe
        for kind,multikey,form,pi,hint,batch in scenarios():
            connection.drop_database(db.name)
            values=[None,0,1,2,3]+([[None,1],[],[1,2]] if multikey else [])
            documents=[{'_id':0,'v':0}]
            for number,value in enumerate(values,1):
                content={'k':value} if form=='flat' else {'a':[{'b':value},{}] if form in ['object','nested'] else {'b':value}}
                documents.append({'_id':number,'v':number,**content})
            if form!='flat':
                for value in [[],[{}],[1],[{}, {'b':[None]}]]:
                    number=len(documents)
                    documents.append({'_id':number,'v':number,'a':value})
            db.rows.insert_many(documents)
            path='k' if form=='flat' else 'a.b'
            spec={'key':{path:1},'name':'candidate','partialFilterExpression':{path:{'$exists':True}}}
            assert db.command({'createIndexes':'rows','indexes':[spec]})['ok']==1
            if form=='object':query={'a':{'$elemMatch':{'b':PREDICATES[pi]}}}
            elif form=='nested':query={'a':{'$elemMatch':{'b':{'$elemMatch':PREDICATES[pi]}}}}
            else:query={path:PREDICATES[pi]}
            command=opening(kind,query,{path:1},{'_id':1,'v':1},batch,hint=hint)
            observed=trace(db,command,lambda:db.rows.update_many({}, {'$set':{'v':99}}))
            rows.append({'case':[kind,multikey,form,pi,hint,batch],
                'documents':[BSON.encode(d).hex() for d in documents],
                'index':BSON.encode(spec).hex(),'command':BSON.encode(command).hex(),
                'trace':[BSON.encode(reply).hex() for reply in observed]})
        connection.drop_database(db.name)
    return rows

def normalized(rows):
    return [row['trace'] for row in rows]

def index_partial_plan_paths(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
