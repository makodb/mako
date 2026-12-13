"""Builtin query variables before and after a timestamp-producing write."""
from itertools import product
from bson import BSON, Timestamp
from bulk_write_cases import raw_command, canonical
from bson.raw_bson import RawBSONDocument


def scenarios():
    return product(range(2),range(3),[False,True],range(7),range(3),range(4),['count','find','aggregate'])


def capture(address,client,rows=None):
    if rows is None:rows=[]
    variables=['$$CLUSTER_TIME','$$CLUSTER_TIME.foo','$$NOW','$$USER_ROLES','$$JS_SCOPE','$$JS_SCOPE.foo','$$IS_MAP_REDUCE']
    with client(address) as connection:
        db=connection.count_builtin_clock_probe;previous=None;warmed=False;seed=None
        for phase,present,view,vi,ei,plan,kind in scenarios():
            if phase and not warmed:
                seed=raw_command(address,'count_builtin_clock_seed',{'insert':'rows','documents':[{'_id':1,'tick':Timestamp(0,0)}]}).raw.hex()
                assert BSON(bytes.fromhex(seed)).decode()['ok']==1
                clock=connection.count_builtin_clock_seed.command({'find':'rows','projection':{'t':'$$CLUSTER_TIME'},'limit':1})
                assert isinstance(clock['cursor']['firstBatch'][0]['t'],Timestamp)
                warmed=True
            if previous!=(phase,present,view):
                connection.drop_database(db.name)
                if present==1:db.create_collection('base')
                if present==2:db.base.insert_many([{'_id':0,'key':0},{'_id':1,'key':1}])
                setup=raw_command(address,db.name,{'create':'v','viewOn':'base','pipeline':[]}).raw.hex()
                previous=(phase,present,view)
            variable=variables[vi]
            expressions=[{'$eq':[variable,None]}, {'$eq':[{'$type':variable},'missing']},
                         {'$and':[False,{'$eq':[variable,None]}]}]
            query={'$expr':expressions[ei]}
            if plan==1:query['_id']=999
            if plan==2:query['_id']={'$in':[]}
            collection='v' if view else 'base'
            if kind=='count':command={'count':collection,'query':query}
            elif kind=='find':command={'find':collection,'filter':query,'projection':{'_id':1}}
            else:command={'aggregate':collection,'pipeline':[{'$match':query},{'$project':{'_id':1}}],'cursor':{}}
            if plan==3:command['hint']={'_id':1}
            reply=raw_command(address,db.name,command)
            rows.append({'case':[phase,present,view,vi,ei,plan,kind],'seed':seed,'setup':setup,
                         'command':BSON.encode(command).hex(),'trace':[reply.raw.hex()]})
            cursor=BSON(reply.raw).decode().get('cursor',{})
            if cursor.get('id'):db.command({'killCursors':cursor['ns'].split('.',1)[1],'cursors':[cursor['id']]})
        connection.drop_database(db.name);connection.drop_database('count_builtin_clock_seed')
    return rows


def normalized(rows):
    return [[canonical(RawBSONDocument(bytes.fromhex(raw))) for raw in row['trace']] for row in rows]


def count_builtin_clocks(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
