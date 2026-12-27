"""Raw bulkWrite replies, eager write effects and cursor continuation."""
from itertools import product
import socket,struct
from bson import BSON,Binary,Int64
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare

def raw_command(address,database,command):
 host,port=address.rsplit(':',1)
 with socket.create_connection((host,int(port)),timeout=120) as wire,wire.makefile('rb') as reader:
  body=b'\0'*5+BSON.encode({**command,'$db':database})
  wire.sendall(struct.pack('<iiii',len(body)+16,1,0,2013)+body)
  header=reader.read(16);assert len(header)==16
  size,_,response_to,opcode=struct.unpack('<iiii',header)
  assert response_to==1 and opcode==2013 and 21<=size<=48_000_000
  body=reader.read(size-16);assert len(body)==size-16 and body[:5]==b'\0'*5
  return RawBSONDocument(body[5:])

def canonical(reply):
    fields={key:reply[key] for key in reply}
    if 'cursor' in fields:
        cursor=fields['cursor']
        assert isinstance(cursor['id'],Int64), ('cursor id type',type(cursor['id']))
        cursor={key:cursor[key] for key in cursor}
        cursor['id']=Int64(bool(cursor['id']))
        fields['cursor']={key:cursor[key] for key in sorted(cursor)}
    return BSON.encode({key:fields[key] for key in sorted(fields)}).hex()

def observe(rows,reference):
    """Artifact runners retain original cursor tokens and raw BSON here."""

def bulk_write_commands(addresses,client):
    expected=None
    codec=CodecOptions(document_class=RawBSONDocument)
    for address in reversed(addresses):
        with client(address) as connection:
         actual=[];labels=[];out=[]
         names=['bulk_probe_a','bulk_probe_b']
         def capture(label,command,present=True,database='admin'):
          for name in names:
           connection.drop_database(name)
           if present:connection[name].rows.insert_many([{'_id':1,'n':1,'a':[1,2]},{'_id':2,'n':2,'a':[3]}])
          reply=raw_command(address,database,command)
          rows=[[r.raw.hex() for r in connection[name].rows.with_options(codec_options=codec).find().sort('_id',1)] for name in names]
          collections=[sorted(connection[name].list_collection_names()) for name in names]
          batches=[];cursor=reply.get('cursor',{});opening=cursor.get('id',0)
          while cursor.get('id'):
           more=raw_command(address,'admin',{'getMore':cursor['id'],'collection':'$cmd.bulkWrite','batchSize':1})
           batches.append(more.raw.hex())
           if not more.get('ok'):break
           cursor=more['cursor']
           assert cursor['id'] in (0,opening), (label,'cursor token changed')
          after=[[r.raw.hex() for r in connection[name].rows.with_options(codec_options=codec).find().sort('_id',1)] for name in names]
          assert after==rows, (label,'getMore changed stored rows',rows,after)
          labels.append(label)
          actual.append([canonical(reply),[canonical(RawBSONDocument(bytes.fromhex(value))) for value in batches],rows,collections])
          out.append({'case':label,'database':database,'present':present,'command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'batches':batches,'rows_before_getmore':rows,'collections':collections})
         ns=[{'ns':'bulk_probe_a.rows'},{'ns':'bulk_probe_b.rows'}]
         insert={'insert':0,'document':{'_id':3,'n':3}}
         update={'update':0,'filter':{'_id':1},'updateMods':{'$inc':{'n':1}}}
         delete={'delete':0,'filter':{'_id':2}}
         base={'bulkWrite':1,'ops':[insert],'nsInfo':ns}
         sets=[[],[insert],[update],[delete],[insert,update,delete],
               [insert,{'insert':1,'document':{'_id':3,'n':4}},dict(update,update=1),delete],
               [{'insert':0,'document':{'_id':1}},insert,{'insert':1,'document':{'_id':1}},dict(update,update=1)],
               [{'update':0,'filter':{},'updateMods':{'$inc':{'n':1}},'multi':True},{'delete':1,'filter':{},'multi':True}],
               [{'update':0,'filter':{'_id':9},'updateMods':{'$set':{'n':9}},'upsert':True}],
               [insert,dict(update,updateMods={'$bad':{'n':1}}),dict(delete,delete=1)]]
         for present,ordered,errors,number,batch in product([False,True],[False,True],[False,True],range(len(sets)),[None,0,1]):
          command={**base,'ops':sets[number],'ordered':ordered,'errorsOnly':errors}
          if batch is not None:command['cursor']={'batchSize':batch}
          capture(['operations',present,ordered,errors,number,batch],command,present)
         options={
          'ordered':[None,0,1,'x',[],{}], 'errorsOnly':[None,0,1,'x',[],{}],
          'cursor':[None,0,[],{}, {'batchSize':-1},{'batchSize':1.5},{'batchSize':'x'},{'x':1}],
          'let':[None,0,[],{}, {'v':2},{'v':'$n'},{'Bad':1}],
          'bypassDocumentValidation':[None,False,True,0,1,'x'],
          'maxTimeMS':[None,0,1.5,-1,'x',Int64(100000)],
          'writeConcern':[None,0,[],{}, {'w':0},{'w':1},{'w':'majority'}],
          'readConcern':[None,0,{}, {'level':'local'},{'level':'majority'}],
          'nsInfo':[None,0,[],{},[None],[{}],[{'ns':'missingdot'}],[{'ns':'.rows'}],[{'ns':'bulk_probe_a.'}],[{'ns':0}],[{'ns':'bulk_probe_a.rows','x':1}]],
          'ops':[None,0,{},[None],[{}],[{'insert':0}],[{'update':0}],[{'delete':0}],[{'x':0}]],
         }
         for field,values in options.items():
          for number,value in enumerate(values):capture(['option',field,number],{**base,field:value})
         for number,operation in enumerate([{'insert':-1,'document':{'_id':3}},{'insert':2,'document':{'_id':3}},
             {'insert':0.5,'document':{'_id':3}},{'insert':None,'document':{'_id':3}}, {'insert':0,'document':None},
             dict(update,filter=None),dict(update,updateMods=None),dict(update,updateMods={}),dict(update,updateMods=[]),
             dict(update,multi=1),dict(update,upsert=1),dict(update,hint='absent'),dict(update,arrayFilters=[]),
             dict(update,updateMods=[{'$set':{'n':'$$v'}}]),dict(update,sort={'n':-1}),
             dict(delete,filter=None),dict(delete,multi=1),dict(delete,hint='absent'),dict(delete,sort={'n':1})]):
          capture(['operation_parser',number],{**base,'ops':[insert,operation,{'insert':1,'document':{'_id':3}}],'ordered':False,'let':{'v':7}})
         for strict in [False,True]:capture(['api',strict],{**base,'apiVersion':'1','apiStrict':strict})
         for value in [None,False,True,0,1,'x']:capture(['help',value],{'bulkWrite':1,'help':value})
         for key in ['ops','nsInfo']:capture(['missing',key],{k:v for k,v in base.items() if k!=key})
         capture(['wrong_database'],base,database='bulk_probe_a')
         for name in names:connection.drop_database(name)
         observe(out,expected is None)
         compare(actual,expected,labels);expected=actual
    return len(actual)
