"""Partial-index membership through builds, writes, hinted reads and uniqueness."""
from itertools import product
from bson import BSON,Regex
from bulk_write_cases import raw_command
from view_creation_cases import normalized as generic_normalized
import re
from uuid import UUID


def normalized(rows):
    uuid = r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}'
    pattern = re.compile(r'\AIndex build failed: (' + uuid + r'): Collection index_partial_write_probe\.rows \( (' + uuid + r') \) :: caused by :: ')
    copied = []
    for row in rows:
        trace = []
        for offset,raw in enumerate(row['trace']):
            reply = BSON(bytes.fromhex(raw)).decode()
            message = reply.get('errmsg', '')
            match = pattern.match(message)
            if match:
                assert reply.get('ok')==0 and reply.get('code')==11000
                assert BSON(bytes.fromhex(row['requests'][offset])).decode().get('createIndexes')=='rows'
                UUID(match[1]); UUID(match[2])
                reply['errmsg'] = 'Index build failed: <build UUID>: Collection index_partial_write_probe.rows ( <collection UUID> ) :: caused by :: ' + message[match.end():]
            trace.append(BSON.encode(reply).hex())
        copied.append({**row, 'trace': trace})
    return generic_normalized(copied)


def filters():
    return [{'enabled':True},{'k':{'$gt':1}},{'k':{'$exists':True}},
        {'k':{'$type':'array'}},{'k':{'$in':[1,3]}},
        {'$or':[{'enabled':True},{'k':0}]},
        {'$and':[{'k':{'$exists':True}},{'m':{'$gt':1}}]},
        {},{'m':{'$type':'int'}},{'k':{'$type':['null','int']}},
        {'k':{'$in':[Regex('x')]}},{'k':{'$all':[4,5]}}]


def scenarios():
    return product(range(len(filters())),[False,True],[False,True],[False,True])


def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.index_partial_write_probe
        for fi,compound,unique,build_existing in scenarios():
            connection.drop_database(db.name)
            spec={'key':{'k':1,'m':1} if compound else {'k':1},'name':'partial',
                'partialFilterExpression':filters()[fi]}
            if unique:spec['unique']=True
            create={'createIndexes':'rows','indexes':[spec]}
            insert={'insert':'rows','documents':[
                {'_id':0,'k':0,'enabled':True,'m':0},
                {'_id':1,'k':1,'enabled':True,'m':1},
                {'_id':2,'k':1,'enabled':False,'m':1},
                {'_id':3,'k':2,'enabled':True,'m':2},
                {'_id':4,'k':3,'enabled':False,'m':3},
                {'_id':5,'k':[4,5],'enabled':True,'m':4},
                {'_id':6,'m':5,'enabled':False},
                {'_id':7,'k':None,'enabled':True,'m':6}], 'ordered':False}
            row={'case':[fi,compound,unique,build_existing],'requests':[],'trace':[]};rows.append(row)
            def command(request):
                row['requests'].append(BSON.encode(request).hex())
                row['trace'].append(raw_command(address,db.name,request).raw.hex())
            def snapshot():
                for request in [
                    {'find':'rows','filter':{},'sort':{'_id':1}},
                    {'find':'rows','filter':{},'sort':{'_id':1},'hint':'partial'},
                    {'count':'rows','query':{},'hint':'partial'},
                    {'find':'rows','filter':{'k':1},'sort':{'_id':1}},
                    {'listIndexes':'rows','cursor':{}}]:command(request)
            for request in ([insert,create] if build_existing else [create,insert]):command(request)
            snapshot()
            mutations=[
                {'insert':'rows','documents':[{'_id':10,'k':1,'enabled':False,'m':1}]},
                {'insert':'rows','documents':[{'_id':11,'k':1,'enabled':True,'m':1}]},
                {'update':'rows','updates':[{'q':{'_id':2},'u':{'$set':{'enabled':True}}}]},
                {'update':'rows','updates':[{'q':{'_id':1},'u':{'$set':{'enabled':False}}}]},
                {'insert':'rows','documents':[{'_id':12,'k':1,'enabled':True,'m':1}]},
                {'update':'rows','updates':[{'q':{'_id':0},'u':{'$set':{'k':9}}}]},
                {'update':'rows','updates':[{'q':{'_id':3},'u':{'k':8,'enabled':False,'m':2}}]},
                {'update':'rows','updates':[{'q':{'_id':20},'u':{'$set':{'k':7,'enabled':True,'m':20}},'upsert':True}]},
                {'delete':'rows','deletes':[{'q':{'_id':5},'limit':1}]},
                {'update':'rows','updates':[{'q':{'_id':6},'u':{'$set':{'k':[1,2],'m':[1,2],'enabled':False}}}]},
                {'delete':'rows','deletes':[{'q':{'enabled':False},'limit':0,'hint':'partial'}]}]
            for request in mutations:command(request);snapshot()
        connection.drop_database(db.name)
    return rows


def index_partial_writes(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
