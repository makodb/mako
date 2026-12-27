"""Views use aggregation variable scope when count and distinct expand their queries."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from view_creation_probe_v2 import normalized as normalize_replies


def scenarios():
    variables=['$$SEARCH_META','$$NOW','$$CLUSTER_TIME','$$USER_ROLES','$$ROOT','$$CURRENT','$$ROOT.key','$$CURRENT.key']
    for variable,form,empty,mode,prefix,present in product(range(8),range(3),[False,True],['count','distinct','find','aggregate'],[False,True],[False,True]):
        value=variables[variable]
        expressions=[{'$eq':[{'$type':value},'missing']},{'$eq':[{'$ifNull':[value,None]},None]},{'$and':[False,{'$eq':[value,None]}]}]
        query={'$expr':expressions[form]}
        if empty:query['_id']={'$in':[]}
        if mode=='count':command={'count':'v','query':query}
        elif mode=='distinct':command={'distinct':'v','key':'key','query':query}
        elif mode=='find':command={'find':'v','filter':query,'sort':{'_id':1}}
        else:command={'aggregate':'v','pipeline':[{'$match':query},{'$sort':{'_id':1}}],'cursor':{}}
        yield [variable,form,empty,mode,prefix,present],command


def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.view_scope_probe;previous=None
        for case,command in scenarios():
            group=case[-2:]
            if group!=previous:
                connection.drop_database(db.name)
                if case[-1]:db.base.insert_many([{'_id':0,'key':0},{'_id':1,'key':1}])
                setup=raw_command(address,db.name,{'create':'v','viewOn':'base','pipeline':[{'$match':{'key':{'$gte':1}}}] if case[-2] else []}).raw.hex();previous=group
            reply=raw_command(address,db.name,command);rows.append({'case':case,'request':BSON.encode(command).hex(),'trace':[setup,reply.raw.hex()]})
            body=BSON(reply.raw).decode();cursor=body.get('cursor',{})
            if cursor.get('id'):db.command({'killCursors':'v','cursors':[cursor['id']]})
        connection.drop_database(db.name)
    return rows


def normalized(rows):
    result=[]
    for row in rows:
        trace=list(row['trace']);body=BSON(bytes.fromhex(trace[1])).decode()
        if body.get('ok') and 'values' in body:
            assert BSON.encode(body)==bytes.fromhex(trace[1])
            body['values']=sorted(body['values'],key=lambda value:BSON.encode({'v':value}));trace[1]=BSON.encode(body).hex()
        result.extend(normalize_replies([{'trace':trace}]))
    return result


def view_scopes(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
