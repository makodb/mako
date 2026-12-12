"""Persistent view definitions, namespace conflicts, validation and read-only commands."""
from bson import BSON, Int64
from uuid import UUID
import math,re
from bson.raw_bson import RawBSONDocument
from bulk_write_cases import raw_command, canonical
from view_creation_probe_v2 import normalized as normalize_replies

def scenarios():
    commands = [
        {'create':'v','viewOn':'base'}, {'create':'v','viewOn':'other'},
        {'create':'v','viewOn':'base','pipeline':[{'$match':{'key':1}}]},
        {'create':'v'}, {'create':'base','viewOn':'v'},
        {'collMod':'v'}, {'collMod':'v','viewOn':'other'},
        {'collMod':'v','pipeline':[{'$match':{'key':1}}]},
        {'collMod':'v','viewOn':None}, {'collMod':'v','pipeline':None},
        {'collMod':'v','viewOn':''}, {'collMod':'v','viewOn':1},
        {'collMod':'v','pipeline':{}}, {'collMod':'v','pipeline':[{}]},
        {'collMod':'v','viewOn':'v'}, {'collMod':'base','viewOn':'other'},
        {'collMod':'missing','pipeline':[]},
        {'insert':'v','documents':[{'_id':7}]},
        {'update':'v','updates':[{'q':{},'u':{'$set':{'x':1}},'multi':True}]},
        {'update':'v','updates':[{'q':{},'u':{'$set':{'x':1}},'upsert':True}]},
        {'delete':'v','deletes':[{'q':{},'limit':0}]},
        {'findAndModify':'v','query':{},'update':{'$set':{'x':1}}},
        {'findAndModify':'v','query':{},'remove':True},
        {'createIndexes':'v','indexes':[{'key':{'key':1},'name':'key_1'}]},
        {'listIndexes':'v'}, {'dropIndexes':'v','index':'*'},
        {'distinct':'v','key':'key'}, {'count':'v','query':{'key':1}},
        {'collStats':'v'}, {'dataSize':'view_catalog_probe.v'},
        {'planCacheClear':'v'}, {'find':'system.views','filter':{},'sort':{'_id':1}},
        {'drop':'v'}, {'drop':'system.views'},
        {'renameCollection':'view_catalog_probe.v','to':'view_catalog_probe.renamed','$db':'admin'},
        {'renameCollection':'view_catalog_probe.base','to':'view_catalog_probe.v','$db':'admin'},
        {'renameCollection':'view_catalog_probe.base','to':'view_catalog_probe.v','dropTarget':True,'$db':'admin'},
    ]
    for source in ['base','missing']:
        for i, command in enumerate(commands):
            yield ['command',source,i], [{'create':'v','viewOn':source,'pipeline':[]}], command
    expressions = [
        {'$divide':[1,0]}, {'$rand':{}}, {'$unknown':1}, '$$missing',
        {'$cond':[False,{'$divide':[1,0]},1]}, {'$literal':{'$unknown':1}},
    ]
    for i, expression in enumerate(expressions):
        yield ['expression',i], [], {'create':'v','viewOn':'base','pipeline':[{'$project':{'x':expression}}]}
    for depth in [1,2,19,20,21]:
        setup=[{'create':f'v{i}','viewOn':f'v{i-1}' if i else 'base'} for i in range(depth)]
        yield ['depth',depth],setup,{'create':'v','viewOn':f'v{depth-1}'}
    for n in [1,2,3]:
        setup=[{'create':f'v{i}','viewOn':f'v{i+1}'} for i in range(n)]
        yield ['cycle',n],setup,{'create':f'v{n}','viewOn':'v0'}
    for stage in [
        {'$lookup':{'from':'v','pipeline':[],'as':'x'}},
        {'$facet':{'x':[{'$lookup':{'from':'v','pipeline':[],'as':'x'}}]}},
        {'$lookup':{'from':'base','pipeline':[{'$lookup':{'from':'v','pipeline':[],'as':'x'}}],'as':'x'}},
    ]:
        yield ['lookup_cycle',len(str(stage))],[],{'create':'v','viewOn':'base','pipeline':[stage]}

def observe(rows, reference):
    pass

def capture(address, client, rows=None):
    if rows is None: rows=[]
    with client(address) as connection:
        db=connection.view_catalog_probe
        for case, setup, command in scenarios():
            connection.drop_database(db.name)
            db.base.insert_many([{'_id':i,'key':i%2} for i in range(4)])
            row={'case':case,'setup':[],'requests':[],'replies':[]};rows.append(row)
            for request in setup:
                reply=raw_command(address,db.name,request)
                row['setup'].append({'request':BSON.encode(request).hex(),'reply':reply.raw.hex()})
            for request in [command, {'listCollections':1,'filter':{'name':{'$in':['v','base','system.views']}},'cursor':{}},
                {'find':'v','filter':{}}, {'find':'base','filter':{}}, {'find':'system.views','filter':{},'sort':{'_id':1}}]:
                row['requests'].append(BSON.encode(request).hex())
                reply=raw_command(address,request.get('$db',db.name),request)
                row['replies'].append(reply.raw.hex())
        connection.drop_database(db.name)
    return rows

def normalized(rows):
    def reply(raw):
        body=BSON(bytes.fromhex(raw)).decode()
        if body.get('ok') and 'values' in body:
            assert BSON.encode(body)==bytes.fromhex(raw), 'normalizer must retain every BSON type and field'
            body['values']=sorted(body['values'],key=lambda value:BSON.encode({'v':value}))
        if 'errmsg' in body:
            def uuid_marker(match):
                UUID(match.group(1))
                return 'UUID("<UUID>")'
            body['errmsg']=re.sub(r'UUID\("([0-9a-f-]{36})"\)',uuid_marker,body['errmsg'])
        cursor=body.get('cursor')
        if cursor and cursor.get('ns','').endswith('$cmd.listCollections'):
            cursor['firstBatch'].sort(key=lambda row:row['name'])
        return normalize_replies([{'trace':[BSON.encode(body).hex()]}])[0][0]
    result=[]
    for row in rows:
        replies=list(row['replies'])
        if row['case']==['expression',1]:
            body=BSON(bytes.fromhex(replies[2])).decode()
            if body['ok']:
                for document in body['cursor']['firstBatch']:
                    value=document['x']
                    assert type(value) is float and math.isfinite(value) and 0<=value<1
                    document['x']='<RANDOM>'
                replies[2]=BSON.encode(body).hex()
        result.append({'setup':[reply(item['reply']) for item in row['setup']],
            'replies':[reply(raw) for raw in replies]})
    return result

def view_catalog(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
