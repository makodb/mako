"""Bulk-write help, literal constants and partially committed multi-writes."""
from itertools import product
from bson import BSON
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command,canonical

def observe(rows,reference):
    """Artifact runner records exact raw replies and stored BSON."""

def scenarios(capture):
    ns=[{'ns':'bulk_edges.rows'}]
    base={'bulkWrite':1,'nsInfo':ns,'ops':[{'insert':0,'document':{'_id':3}}]}
    for value,mode in product([False,True,1],['valid','empty','badnamespace','badupdate','wrongdb']):
     command={**base,'help':value}
     if mode=='empty':command['ops']=[]
     if mode=='badnamespace':command['nsInfo']=[{'ns':'.x'}]
     if mode=='badupdate':command['ops']=[{'update':0,'filter':{},'updateMods':{'$bad':1}}]
     capture(['help',value,mode],command,[],database='bulk_edges' if mode=='wrongdb' else 'admin')
    for name in ['','Bad','_v','1v','$v','a.b','a b','ROOT','CURRENT','NOW','REMOVE','é']:
     command={**base,'ops':[{'update':0,'filter':{'_id':1},'updateMods':[{'$set':{'out':'$$'+name}}],'constants':{name:7}}]}
     capture(['constant_name',name],command,[{'_id':1,'n':0}])
    for kind,ordered,mode in product(['update','delete'],[False,True],['success','runtime_query','runtime_update','unique','immutable']):
     operation={kind:0,'filter':{},'multi':True}
     rows=[{'_id':1,'n':1},{'_id':2,'n':0},{'_id':3,'n':2}]
     if kind=='update':operation['updateMods']={'$inc':{'n':1}}
     if mode=='runtime_query':operation['filter']={'$expr':{'$gt':[{'$divide':[1,'$n']},0]}}
     if kind=='update' and mode=='runtime_update':operation['updateMods']=[{'$set':{'out':{'$divide':[1,'$n']}}}]
     if kind=='update' and mode=='unique':operation['updateMods']={'$set':{'n':4}}
     if kind=='update' and mode=='immutable':operation['updateMods']=[{'$set':{'_id':{'$add':['$_id',1]}}}]
     command={**base,'ordered':ordered,'ops':[{'insert':0,'document':{'_id':4,'n':3}},operation,{'insert':0,'document':{'_id':5,'n':8}}]}
     capture(['multi',kind,ordered,mode],command,rows,unique=mode=='unique')
    for op,strict in product([{'update':0,'filter':{},'updateMods':{'$inc':{'n':1}},'multi':True,'sort':{'n':1}}, {'update':0,'filter':{},'updateMods':{'$inc':{'n':1}},'sort':{'n':1}}],[False,True]):
     capture(['sort',op.get('multi',False),strict],{**base,'ops':[op],'apiVersion':'1','apiStrict':strict},[{'_id':1,'n':1},{'_id':2,'n':0}])

def bulk_write_edges(addresses,client):
    expected=None
    codec=CodecOptions(document_class=RawBSONDocument)
    for address in reversed(addresses):
        with client(address) as connection:
            actual=[];labels=[];out=[]
            def capture(label,command,rows,unique=False,database='admin'):
                connection.drop_database('bulk_edges')
                if rows:connection.bulk_edges.rows.insert_many(rows)
                if unique:connection.bulk_edges.rows.create_index('n',name='unique_n',unique=True)
                reply=raw_command(address,database,command)
                stored=[r.raw.hex() for r in connection.bulk_edges.rows.with_options(codec_options=codec).find().sort('_id',1)]
                collections=sorted(connection.bulk_edges.list_collection_names())
                labels.append(label);actual.append([canonical(reply),stored,collections])
                out.append({'case':label,'initial':BSON.encode({'rows':rows}).hex(),'unique':unique,'database':database,'command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'rows':stored,'collections':collections})
            scenarios(capture)
            connection.drop_database('bulk_edges')
            observe(out,expected is None)
            compare(actual,expected,labels);expected=actual
    return len(actual)
