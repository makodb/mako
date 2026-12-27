"""Session metadata combinations, binary subtypes and unacknowledged writes."""
from bson import BSON,Binary,Int64
import itertools
from session_metadata_cases import a,b,summary
from bulk_write_cases import raw_command
from aggregate_cases import compare

def observe(rows,reference):pass

def requests():
    for key,size in [('id',16),('uid',32)]:
     for subtype in [0,1,2,3,4,5,6,7,8,9,10,128]:
      yield (['subtype',key,subtype],{'ping':1,'lsid':{'id':a,key:Binary(b'\0' if subtype==7 else b'a'*size,subtype)}})
    for key in ['id','uid','txnUUID','txnNumber','x']:
     for value in [None,0,Int64(0),False,{},'x',a,b]:yield (['nested',key,repr(value)],{'ping':1,'lsid':{'id':a,key:value}})
    for number, (lsid,txn,auto,start) in enumerate(itertools.product([None,{}, {'id':a}, {'id':a,'txnUUID':b}], [None,Int64(-1),Int64(0)], [None,False,True], [None,False,True])):
     for kind in ['ping','find','insert']:
      base={'ping':{'ping':1},'find':{'find':'rows','batchSize':0},'insert':{'insert':'rows','documents':[{'_id':number}]}}[kind]
      yield (['combination',number,kind],{**base,'lsid':lsid,'txnNumber':txn,'autocommit':auto,'startTransaction':start})
    for number,(lsid,txn,auto,wc) in enumerate(itertools.product([None,{}, {'id':a}, {'id':a,'txnUUID':b}],[None,Int64(-1),Int64(0)],[None,False,True],[{'w':0},{'w':1},1])):
     yield (['writeConcern',number],{'insert':'w0','documents':[{'_id':number}],'lsid':lsid,'txnNumber':txn,'autocommit':auto,'writeConcern':wc})

def session_options(addresses,client):
    expected=None
    for address in reversed(addresses):
        actual,labels,captures=[],[],[]
        with client(address) as connection:
            connection.drop_database('session_options')
            for label,command in requests():
                reply=raw_command(address,'session_options',command)
                value=summary(reply);actual.append(value);labels.append(label)
                captures.append({'case':label,'database':'session_options','command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'summary':value})
            stored=list(connection.session_options.w0.find().sort('_id',1))
            assert stored==[{'_id':i} for i in [0,1,54,55]],stored
            connection.drop_database('session_options')
        observe(captures,expected is None);compare(actual,expected,labels);expected=actual
    return len(actual)
