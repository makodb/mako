"""Ordinary write command envelope validation and duplicate-key payloads."""
from itertools import product
from bson import BSON,Int64,Decimal128
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command,canonical

def observe(rows,reference):pass

def insert_envelopes(addresses,client):
 expected=None;codec=CodecOptions(document_class=RawBSONDocument)
 for address in reversed(addresses):
  out=[];labels=[];actual=[]
  with client(address) as connection:
   db=connection.insert_envelopes
   for kind,ordered in product(['insert'],[False,True]):
    base={'insert':'rows','documents':[{'_id':3,'n':3},{'_id':4,'n':4}]}
    field='documents';items=base[field];specs=[]
    for key,values in [
     ('ordered',[None,0,1,[],True,False]),
     ('writeConcern',[None,{},1,[],{'w':1},{'w':0},{'w':'majority'},{'w':'bad'},{'w':2,'wtimeout':1},{'w':-1},{'w':1.0},{'w':Decimal128('1')},{'w':True},{'w':None},{'j':None},{'j':True},{'j':1},{'wtimeout':1},{'wtimeoutMS':1},{'unknown':1}]),
     ('bypassDocumentValidation',[None,False,True,0,1,[],{}]),
     ('bypassEmptyTsReplacement',[None,False,True,0,1,[]]),
     (field,[None,[],{},1,[None],[None,items[0]],[items[0],None],[items[0],1]]),
    ]:
     for i,value in enumerate(values):specs.append(([key,i],{key:value},()))
    specs.extend([('missing_batch',{},(field,)),('unknown_field',{'unknown':1},())])
    for label,patch,removed in specs:
     connection.drop_database(db.name);rows=db.rows;rows.insert_many([{'_id':1,'n':1},{'_id':2,'n':2}])
     command={**base,'ordered':ordered,**patch}
     for key in removed:command.pop(key,None)
     reply=raw_command(address,db.name,command);stored=[x.raw.hex() for x in rows.with_options(codec_options=codec).find().sort('_id',1)]
     case=[kind,ordered,label];out.append({'case':case,'command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'rows':stored,'collections':sorted(db.list_collection_names())});labels.append(case);actual.append([canonical(reply),stored])
   for ordered,number,index in product([False,True],[2,Int64(2),2.0,Decimal128('2')],['identifier','secondary']):
    connection.drop_database(db.name);rows=db.rows
    rows.insert_one({'_id':number,'n':number})
    if index=='secondary':rows.create_index('n',name='unique_n',unique=True)
    command={'insert':'rows','ordered':ordered,'documents':[{'_id':100,'n':100},{'_id':number if index=='identifier' else 3,'n':number},{'_id':101,'n':101}]}
    reply=raw_command(address,db.name,command);stored=[x.raw.hex() for x in rows.with_options(codec_options=codec).find().sort('_id',1)]
    case=['duplicate',ordered,index,BSON.encode({'n':number}).hex()];out.append({'case':case,'command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'rows':stored,'collections':sorted(db.list_collection_names())});labels.append(case);actual.append([canonical(reply),stored])
   connection.drop_database(db.name)
  observe(out,expected is None);compare(actual,expected,labels);expected=actual
 return len(actual)
