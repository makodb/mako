"""Ordinary and sparse sorted multikey trial cursor and catalog lifetimes."""
from itertools import product
from bson import BSON
from find_error_cases import trace

def scenarios():
    return product(['find','aggregate'],[1,-1],[0,1],
                   ['leave','enter','move','reinsert','update','hide','drop','recreate'],[False,True],[0,2],[90,140])

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.index_secondary_sorted_trial_lifetime_probe
        for kind,direction,batch,action,sparse,warm,target in scenarios():
            connection.drop_database(db.name)
            documents=[{'_id':i,'k':[i,i+200],'n':int(1<=i<=148),'v':i} for i in reversed(range(150))]
            db.rows.insert_many(documents)
            spec={'key':{'k':direction},'name':'candidate',**({'sparse':True} if sparse else {})}
            assert db.command({'createIndexes':'rows','indexes':[spec]})['ok']==1
            query={'k':{'$gte':0,'$lte':348},'n':1};projection={'_id':1,'v':1}
            if kind=='find':command={'find':'rows','filter':query,'projection':projection,'batchSize':batch,'sort':{'k':direction}}
            else:command={'aggregate':'rows','pipeline':[{'$match':query},{'$sort':{'k':direction}},{'$project':projection}],'cursor':{'batchSize':batch}}
            for _ in range(warm):
                warm_command=dict(command)
                if kind=='find':warm_command['batchSize']=1000
                else:warm_command['cursor']={'batchSize':1000}
                assert not db.command(warm_command)['cursor']['id']
            def mutate():
                if action=='leave':db.rows.update_one({'_id':target},{'$set':{'n':0,'v':99}})
                elif action=='enter':db.rows.update_one({'_id':149 if direction==1 else 0},{'$set':{'n':1,'v':99}})
                elif action=='move':db.rows.update_one({'_id':target},{'$set':{'k':500 if direction==1 else -50,'v':99}})
                elif action=='reinsert':
                    db.rows.delete_one({'_id':target});db.rows.insert_one({'_id':target,'k':target,'n':1,'v':99})
                elif action=='update':db.rows.update_many({}, {'$set':{'v':99}})
                elif action=='hide':db.command({'collMod':'rows','index':{'name':'candidate','hidden':True}})
                else:
                    db.rows.drop_index('candidate')
                    if action=='recreate':assert db.command({'createIndexes':'rows','indexes':[spec]})['ok']==1
            observed=trace(db,command,mutate)
            rows.append({'case':[kind,direction,batch,action,sparse,warm,target],
                         'documents':[BSON.encode(d).hex() for d in documents],
                         'index':BSON.encode(spec).hex(),'command':BSON.encode(command).hex(),
                         'trace':[BSON.encode(reply).hex() for reply in observed]})
        connection.drop_database(db.name)
    return rows

def normalized(rows):
    result=[]
    for row in rows:
        replies=[BSON(bytes.fromhex(h)).decode() for h in row['trace']]
        for reply in replies:
            if reply.get('code')==175:
                code,name=reply['code'],reply['codeName'];reply.clear();reply.update(code=code,codeName=name)
        result.append([BSON.encode(reply).hex() for reply in replies])
    return result

def index_secondary_sorted_trial_lifetimes(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[r['case'] for r,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
