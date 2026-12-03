"""Standalone write hints, scan order, partial failures and ordered continuation."""
from itertools import product
from bson import BSON
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command,canonical

def observe(rows,reference):
    """Artifact runners preserve complete requests, replies and stored BSON."""

def statement_hints(addresses,client):
    expected=None
    codec=CodecOptions(document_class=RawBSONDocument)
    for address in reversed(addresses):
        out=[];labels=[];actual=[]
        with client(address) as connection:
            hints=[None,{}, {'$natural':1},{'$natural':-1},'_id_',{'_id':1},'n_1',{'n':1},'absent']
            for state,kind,hint_index,mode,ordered in product(['missing','empty','populated'],['update','delete'],range(9),['increment','query_error','update_error','upsert'],[False,True]):
             connection.drop_database('statement_hint_probe');db=connection.statement_hint_probe;rows=db.rows
             if state=='populated':rows.insert_many([{'_id':1,'n':3},{'_id':2,'n':1},{'_id':3,'n':2},{'_id':4,'n':0}])
             if state!='missing':rows.create_index('n',name='n_1')
             operation={'q':{'n':{'$gte':1}}}
             if hints[hint_index] is not None:operation['hint']=hints[hint_index]
             if kind=='update':operation.update({'u':{'$inc':{'n':1}},'multi':True})
             else:operation['limit']=0
             division={'$divide':[1,{'$subtract':['$n',2]}]}
             if mode=='query_error' or mode=='update_error' and kind=='delete':operation['q']['$expr']={'$gt':[division,0]}
             if mode=='update_error' and kind=='update':operation['u']=[{'$set':{'n':{'$add':['$n',1]},'out':division}}]
             if mode=='upsert':
              operation['q']={'_id':9}
              if kind=='update':operation['upsert']=True
             if kind=='update':
              statements=[{'q':{'_id':-1},'u':{'$inc':{'n':1}}},operation,{'q':{'_id':99},'u':{'$set':{'later':True}},'upsert':True}]
              command={'update':'rows','ordered':ordered,'updates':statements}
             else:
              statements=[{'q':{'_id':-1},'limit':1},operation,{'q':{'_id':4},'limit':1}]
              command={'delete':'rows','ordered':ordered,'deletes':statements}
             reply=raw_command(address,db.name,command)
             stored=[row.raw.hex() for row in rows.with_options(codec_options=codec).find().sort('_id',1)]
             label=[state,kind,hint_index,mode,ordered]
             out.append({'case':label,'command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'rows':stored,'collections':sorted(db.list_collection_names())})
             labels.append(label);actual.append([canonical(reply),stored,sorted(db.list_collection_names())])
        observe(out,expected is None)
        compare(actual,expected,labels);expected=actual
    return len(actual)
