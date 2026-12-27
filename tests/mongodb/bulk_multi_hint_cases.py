"""Multi-write natural/index hints, indexed key changes and partial failures."""
from itertools import product
from bson import BSON
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command,canonical

def observe(rows,reference):
    """Artifact runners retain raw BSON replies and stored states."""

def bulk_multi_hints(addresses,client):
    expected=None
    codec=CodecOptions(document_class=RawBSONDocument)
    for address in reversed(addresses):
        with client(address) as connection:
         out=[];labels=[];actual=[]
         ns=[{'ns':'bulk_multi_probe.rows'},{'ns':'bulk_multi_probe.sentinel'}]
         hints=[None,{}, {'$natural':1},{'$natural':-1},'_id_',{'_id':1},'n_1',{'n':1},'absent']
         for state,kind,hint_index,mode,ordered in product(['missing','empty','populated'],['update','delete'],range(len(hints)),['increment','query_error','update_error','upsert'],[False,True]):
          connection.drop_database('bulk_multi_probe')
          rows=connection.bulk_multi_probe.rows
          if state=='populated':rows.insert_many([{'_id':1,'n':3},{'_id':2,'n':1},{'_id':3,'n':2},{'_id':4,'n':0}])
          if state!='missing':rows.create_index('n',name='n_1')
          operation={kind:0,'filter':{'n':{'$gte':1}},'multi':True}
          if hints[hint_index] is not None:operation['hint']=hints[hint_index]
          if kind=='update':operation['updateMods']={'$inc':{'n':1}}
          division={'$divide':[1,{'$subtract':['$n',2]}]}
          if mode=='query_error' or mode=='update_error' and kind=='delete':operation['filter']['$expr']={'$gt':[division,0]}
          if mode=='update_error' and kind=='update':operation['updateMods']=[{'$set':{'n':{'$add':['$n',1]},'out':division}}]
          if mode=='upsert':
           operation['filter']={'_id':9}
           if kind=='update':operation['upsert']=True
          command={'bulkWrite':1,'nsInfo':ns,'ordered':ordered,'ops':[{'insert':1,'document':{'_id':1,'position':'before'}},operation,{'insert':1,'document':{'_id':2,'position':'after'}}]}
          reply=raw_command(address,'admin',command)
          stored=[[row.raw.hex() for row in connection.bulk_multi_probe[name].with_options(codec_options=codec).find().sort('_id',1)] for name in ['rows','sentinel']]
          collections=sorted(connection.bulk_multi_probe.list_collection_names())
          label=[state,kind,hint_index,mode,ordered]
          out.append({'case':label,'command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'rows':stored,'collections':collections})
          labels.append(label);actual.append([canonical(reply),stored,collections])
         connection.drop_database('bulk_multi_probe')
         observe(out,expected is None)
         compare(actual,expected,labels);expected=actual
    return len(actual)
