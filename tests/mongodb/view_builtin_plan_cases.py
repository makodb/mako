"""Compare builtin variable failures across source planning and view expansion."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from view_creation_probe_v2 import normalized as normalize_replies


def base_scenarios():
    expressions=[{'$eq':['$$CLUSTER_TIME',None]},
                 {'$eq':[{'$ifNull':['$$CLUSTER_TIME',None]},None]},
                 {'$eq':[{'$type':'$$CLUSTER_TIME'},'missing']},
                 {'$and':[False,{'$eq':['$$CLUSTER_TIME',None]}]},
                 {'$cond':[False,{'$eq':['$$CLUSTER_TIME',None]},True]}]
    tails=[[],[{'$count':'n'}],[{'$group':{'_id':None,'n':{'$sum':1}}}],
           [{'$sort':{'_id':1}}],[{'$project':{'_id':1}}],
           [{'$set':{'value':1}},{'$count':'n'}],
           [{'$replaceWith':'$$ROOT'},{'$count':'n'}],
           [{'$project':{'key':1}},{'$count':'n'}],
           [{'$limit':1},{'$count':'n'}],
           [{'$skip':1},{'$count':'n'}],
           [{'$count':'n'},{'$project':{'n':1}}],
           [{'$group':{'_id':None,'n':{'$sum':1}}},{'$project':{'n':1}}],
           'count','find']
    for present,view,expr,shape,plan in product(range(3),[False,True],range(5),range(14),range(4)):
        query={'$expr':expressions[expr]}
        if plan==1:query['_id']={'$in':[]}
        if plan==2:query['_id']=999
        collection='v' if view else 'base'
        tail=tails[shape]
        if tail=='count':command={'count':collection,'query':query}
        elif tail=='find':command={'find':collection,'filter':query,'sort':{'_id':1}}
        else:command={'aggregate':collection,'pipeline':[{'$match':query},*tail],'cursor':{}}
        if plan==3:command['hint']={'_id':1}
        yield [present,view,expr,shape,plan],command


def scenarios():
    def replace(value,path):
        if isinstance(value,dict):return {k:replace(v,path) for k,v in value.items()}
        if isinstance(value,list):return [replace(v,path) for v in value]
        return path if value=='$$CLUSTER_TIME' else value
    for case,command in base_scenarios():
        for path in ['$$CLUSTER_TIME','$$CLUSTER_TIME.foo','$$CLUSTER_TIME.foo.bar']:
            yield [*case,path],replace(command,path)


def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.view_builtin_plan_probe;previous=None
        for case,command in scenarios():
            group=case[:2]
            if group!=previous:
                connection.drop_database(db.name)
                if case[0]==1:db.create_collection('base')
                if case[0]==2:db.base.insert_many([{'_id':0,'key':0},{'_id':1,'key':1}])
                setup=raw_command(address,db.name,{'create':'v','viewOn':'base','pipeline':[]}).raw.hex();previous=group
            reply=raw_command(address,db.name,command)
            rows.append({'case':case,'request':BSON.encode(command).hex(),'trace':[setup,reply.raw.hex()]})
            cursor=BSON(reply.raw).decode().get('cursor',{})
            if cursor.get('id'):db.command({'killCursors':cursor['ns'].split('.',1)[1],'cursors':[cursor['id']]})
        connection.drop_database(db.name)
    return rows


def normalized(rows):
    return normalize_replies(rows)


def view_builtin_plans(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
