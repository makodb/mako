"""Write command validation precedence and write concern BSON coercions."""
from itertools import combinations,product
from bson import BSON,Int64,Decimal128
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command,canonical

def observe(rows,reference):pass

def write_envelope_phases(addresses,client):
 expected=None;codec=CodecOptions(document_class=RawBSONDocument)
 for address in reversed(addresses):
  captures=[];labels=[];actual=[]
  with client(address) as connection:
   db=connection.write_envelope_phases
   def capture(label,command):
    connection.drop_database(db.name);db.rows.insert_many([{'_id':1,'n':1},{'_id':2,'n':2}])
    reply=raw_command(address,db.name,command)
    stored=[row.raw.hex() for row in db.rows.with_options(codec_options=codec).find().sort('_id',1)]
    captures.append({'case':label,'command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'rows':stored,'collections':sorted(db.list_collection_names())});labels.append(label);actual.append([canonical(reply),stored])
   for kind in ['update','delete']:
    field='updates' if kind=='update' else 'deletes';valid={'q':{'_id':1},**({'u':{'$inc':{'n':1}}} if kind=='update' else {'limit':1})}
    options=[('ordered',0),('bypassDocumentValidation',[]),('bypassEmptyTsReplacement',None),(field,[{}]),(field,[]),('let',[]),('unknown',1),('writeConcern',None),('writeConcern',{'w':-1}),('writeConcern',{'w':2}),('writeConcern',{'j':True,'fsync':True})]
    for (i,left),(j,right) in combinations(enumerate(options),2):
     if left[0]==right[0]:continue
     for reverse in [False,True]:
      pair=[right,left] if reverse else [left,right];command={kind:'rows'}
      if field not in [left[0],right[0]]:command[field]=[valid]
      command.update(pair);capture(['phase',kind,i,j,reverse],command)
    values=[None,True,False,0,1,-1,0.9,-0.9,1.9,50.9,51,Int64(2**63-1),float('nan'),float('inf'),float('-inf'),Decimal128('-0.9'),Decimal128('1.9'),Decimal128('NaN'),Decimal128('Infinity'),'', 'majority','bad',[],{}, {'tag':1},{'tag':'bad'}]
    for option,items in [('w',values),('j',values[:16]+['bad',[],{}]),('fsync',values[:16]+['bad',[],{}]),('wtimeout',values+[2**31,Decimal128('2147483647.9'),Int64(-2**63)])]:
     for i,value in enumerate(items):capture(['concern',kind,option,i],{kind:'rows',field:[valid],'writeConcern':{option:value}})
    for w,j,fsync in product([0,1],[None,False,True],[None,False,True]):
     concern={'w':w}
     if j is not None:concern['j']=j
     if fsync is not None:concern['fsync']=fsync
     capture(['concern_combination',kind,w,j,fsync],{kind:'rows',field:[valid],'writeConcern':concern})
   connection.drop_database(db.name)
  observe(captures,expected is None);compare(actual,expected,labels);expected=actual
 return len(actual)
