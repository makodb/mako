"""Ordinary write command envelope validation and duplicate-key payloads."""
from itertools import product
from bson import BSON,Int64,Decimal128
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command,canonical

def observe(rows,reference):pass

def write_envelopes(addresses,client):
 expected=None;codec=CodecOptions(document_class=RawBSONDocument)
 for address in reversed(addresses):
  out=[];labels=[];actual=[]
  with client(address) as connection:
   db=connection.write_envelopes
   for kind,ordered in product(['update','delete'],[False,True]):
    base=({'update':'rows','updates':[{'q':{'_id':1},'u':{'$inc':{'n':10}}},{'q':{'_id':2},'u':{'$inc':{'n':10}}}]} if kind=='update' else {'delete':'rows','deletes':[{'q':{'_id':1},'limit':1},{'q':{'_id':2},'limit':1}]})
    field='updates' if kind=='update' else 'deletes';items=base[field];specs=[]
    for key,values in [
     ('ordered',[None,0,1,[],True,False]),
     ('writeConcern',[None,{},1,[],{'w':1},{'w':0},{'w':'majority'},{'w':'bad'},{'w':2,'wtimeout':1},{'w':-1},{'w':1.0},{'w':Decimal128('1')},{'w':True},{'w':None},{'j':None},{'j':True},{'j':1},{'wtimeout':1},{'wtimeoutMS':1},{'unknown':1}]),
     ('bypassDocumentValidation',[None,False,True,0,1,[],{}]),
     ('bypassEmptyTsReplacement',[None,False,True,0,1,[]]),
     (field,[None,[],{},1,[None],[None,items[0]],[items[0],None],[items[0],1],[items[0],{}]]),
    ]:
     for i,value in enumerate(values):specs.append(([key,i],{key:value},()))
    specs.extend([('missing_batch',{},(field,)),('unknown_field',{'unknown':1},())])
    for label,patch,removed in specs:
     connection.drop_database(db.name);rows=db.rows;rows.insert_many([{'_id':1,'n':1},{'_id':2,'n':2}])
     command={**base,'ordered':ordered,**patch}
     for key in removed:command.pop(key,None)
     reply=raw_command(address,db.name,command);stored=[x.raw.hex() for x in rows.with_options(codec_options=codec).find().sort('_id',1)]
     case=[kind,ordered,label];out.append({'case':case,'command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'rows':stored,'collections':sorted(db.list_collection_names())});labels.append(case);actual.append([canonical(reply),stored])
   for ordered,multi,shape,number in product([False,True],[False,True],['modifier','replacement','pipeline'],[2,Int64(2),2.0,Decimal128('2')]):
    connection.drop_database(db.name);rows=db.rows;rows.insert_many([{'_id':1,'n':1},{'_id':2,'n':number},{'_id':100,'n':100},{'_id':101,'n':101}]);rows.create_index('n',name='unique_n',unique=True)
    update={'$set':{'n':number}} if shape=='modifier' else {'n':number} if shape=='replacement' else [{'$set':{'n':number}}]
    command={'update':'rows','ordered':ordered,'updates':[{'q':{'_id':100},'u':{'$set':{'visited':True}}},{'q':{'_id':1},'u':update,'multi':multi},{'q':{'_id':101},'u':{'$set':{'visited':True}}}]}
    reply=raw_command(address,db.name,command);stored=[x.raw.hex() for x in rows.with_options(codec_options=codec).find().sort('_id',1)]
    case=['duplicate',ordered,multi,shape,BSON.encode({'n':number}).hex()];out.append({'case':case,'command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'rows':stored,'collections':sorted(db.list_collection_names())});labels.append(case);actual.append([canonical(reply),stored])
   connection.drop_database(db.name)
  observe(out,expected is None);compare(actual,expected,labels);expected=actual
 return len(actual)
