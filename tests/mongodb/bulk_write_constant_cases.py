"""Per-operation bulk write errors, collection creation and constant bindings."""
from itertools import product
from bson import BSON
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command,canonical

def observe(rows,reference):
    """Artifact runners retain raw reference observations."""

def bulk_write_constant_queries(addresses,client):
    expected=None
    codec=CodecOptions(document_class=RawBSONDocument)
    for address in reversed(addresses):
        with client(address) as connection:
         labels=[];actual=[];out=[]
         names=['bulk_phase_a','bulk_phase_b'];ns=[{'ns':name+'.rows'} for name in names]
         def capture(label,command,state,unique=False):
          for name in names:
           connection.drop_database(name)
           if state=='populated':connection[name].rows.insert_many([{'_id':1,'n':0,'a':[1,2]},{'_id':2,'n':1,'a':[3]}])
           if state=='empty':connection[name].create_collection('rows')
          if unique:connection[names[1]].rows.create_index('n',name='unique_n',unique=True)
          reply=raw_command(address,'admin',command)
          rows=[[r.raw.hex() for r in connection[name].rows.with_options(codec_options=codec).find().sort('_id',1)] for name in names]
          collections=[sorted(connection[name].list_collection_names()) for name in names]
          labels.append(label)
          actual.append([canonical(reply),rows,collections])
          out.append({'case':label,'state':state,'unique':unique,'command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'rows':rows,'collections':collections})

         for name,value,query_value in product(['v','Bad',''],[7,'$n',None],[5,7]):
          operation={'update':1,'filter':{'_id':1,'$expr':{'$eq':['$$v',query_value]}},'updateMods':[{'$set':{'out':'$$v'}}],'constants':{name:value}}
          command={'bulkWrite':1,'ops':[operation],'nsInfo':ns,'let':{'v':5}}
          capture(['constants_query',name,BSON.encode({'v':value}).hex(),query_value],command,'populated')
         for name in names:connection.drop_database(name)
         observe(out,expected is None)
         compare(actual,expected,labels);expected=actual
    return len(actual)
