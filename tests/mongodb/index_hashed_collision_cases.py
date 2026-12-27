"""Reference audit of colliding hash bounds, sort elision and cursor batches."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from automatic_sort_cases import opening
from find_error_cases import trace

def scenarios():
    return product(range(2),[False,True],[1,-1],['find','aggregate'],[False,True],[0,1],[0,2],range(2))

def capture(address,client,rows=None):
    if rows is None:rows=[]
    patterns=[{'k':'hashed'},{'k':'hashed','p':-1}]
    with client(address) as connection:
        db=connection.index_hashed_collision_probe
        for ki,reverse,direction,kind,hinted,batch,limit,sort_kind in scenarios():
            connection.drop_database(db.name)
            docs=[{'_id':i,'k':value,'p':i%2,'v':i} for i,value in enumerate([2.9,2.1,2.9,2.1,2.7,3])]
            if reverse:docs.reverse()
            spec={'key':patterns[ki],'name':'candidate'}
            db.rows.insert_many(docs);assert db.command({'createIndexes':'rows','indexes':[spec]})['ok']==1
            query={'k':{'$in':[2.1,2.9]}}
            sort={'k':direction} if sort_kind==0 else {'p':1,'k':direction}
            hint={'hint':'candidate'} if hinted else {}
            command=opening(kind,query,sort,{'_id':1,'k':1,'p':1,'v':1},batch,limit=limit,**hint)
            explain=raw_command(address,db.name,{'explain':command,'verbosity':'executionStats'}).raw.hex()
            observed=trace(db,command,lambda:db.rows.update_many({}, {'$set':{'v':99}}))
            rows.append({'case':[ki,reverse,direction,kind,hinted,batch,limit,sort_kind],
                         'documents':[BSON.encode(doc).hex() for doc in docs],
                         'index':BSON.encode(spec).hex(),'command':BSON.encode(command).hex(),
                         'explain':explain,'trace':[BSON.encode(reply).hex() for reply in observed]})
        connection.drop_database(db.name)
    return rows

def normalized(rows):
    return [row['trace'] for row in rows]


def index_hashed_collision(addresses,client):
    from index_hashed_compare import compare
    return compare(addresses,client,capture,'collision')
