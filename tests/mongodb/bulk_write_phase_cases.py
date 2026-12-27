"""Per-operation bulk write errors, collection creation and constant bindings."""
from itertools import product
from bson import BSON
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command,canonical

def observe(rows,reference):
    """Artifact runners retain raw reference observations."""

def bulk_write_phases(addresses,client):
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

         changes=[({}, {'let':{'x':'$n'}}),({}, {'let':{'Bad':1}}),
          ({'updateMods':{'$bad':{'n':1}}},{}),({'filter':{'$bad':1}},{}),
          ({'filter':{'_id':1,'$expr':{'$divide':[1,'$n']}}},{}),
          ({'updateMods':[{'$set':{'n':{'$divide':[1,'$n']}}}]},{}),
          ({'updateMods':{'$set':{'_id':2}}},{}),({'updateMods':{'$set':{'n':1}}},{}),
          ({'hint':'absent'},{}),({'arrayFilters':[{'i':1}]},{}),
          ({'sort':{'n':0}},{}),({'updateMods':[{'$unknown':1}]},{})]
         for state,ordered,upsert,number in product(['missing','empty','populated'],[False,True],[False,True],range(len(changes))):
          operation={'update':1,'filter':{'_id':1},'updateMods':{'$inc':{'n':1}},'upsert':upsert,**changes[number][0]}
          command={'bulkWrite':1,'ops':[{'insert':0,'document':{'_id':3}},operation,{'insert':0,'document':{'_id':4}}],'nsInfo':ns,'ordered':ordered,**changes[number][1]}
          capture(['phase',state,ordered,upsert,number],command,state,unique=number==7)
         for ordered,let,constants,pipeline in product([False,True],[{'v':5},{'v':'$n'}],[None,{}, {'v':7},{'v':'$n'}],[False,True]):
          operation={'update':1,'filter':{'_id':1},'updateMods':[{'$set':{'out':'$$v'}}] if pipeline else {'$set':{'out':'$$v'}}}
          if constants is not None:operation['constants']=constants
          command={'bulkWrite':1,'nsInfo':ns,'ordered':ordered,'let':let,'ops':[{'insert':0,'document':{'_id':3}},operation,{'delete':0,'filter':{'_id':1}}]}
          capture(['constants',ordered,BSON.encode(let).hex(),BSON.encode({'c':constants}).hex(),pipeline],command,'populated')
         for name in names:connection.drop_database(name)
         observe(out,expected is None)
         compare(actual,expected,labels);expected=actual
    return len(actual)
