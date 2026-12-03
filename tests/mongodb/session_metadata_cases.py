"""Session metadata and standalone transaction rejection, using raw OP_MSG."""
from bson import BSON,Binary,Int64,Decimal128
import hashlib
from aggregate_cases import compare
from bulk_write_cases import raw_command

a=Binary(bytes.fromhex('00112233445546778899aabbccddeeff'),4)
b=Binary(bytes.fromhex('11112233445546778899aabbccddeeff'),4)
uid=Binary(hashlib.sha256(b'').digest(),0)
values=[None,False,0,1,Int64(1),1.0,'x',[],{}, {'id':None},{'id':'x'},{'id':a},{'id':Binary(b'a',4)},{'id':Binary(a,0)},{'id':Binary(a,3)}, {'id':a,'x':1}, {'x':1}, {'id':a,'uid':None}, {'id':a,'uid':'x'}, {'id':a,'uid':Binary(b'a')}, {'id':a,'uid':Binary(b'a'*32)}, {'id':a,'uid':uid}, {'id':a,'uid':Binary(b'a'*32,4)}, {'id':a,'txnNumber':Int64(1)},{'id':a,'txnUUID':b},{'id':a,'txnUUID':b,'txnNumber':Int64(1)}]
fields={'lsid':values,'txnNumber':[None,0,Int64(0),Int64(-1),1.0,'x',False], 'autocommit':[None,False,True,0,'x'], 'startTransaction':[None,False,True,1], 'txnRetryCounter':[None,0,Int64(0),-1,'x'], 'startOrContinueTransaction':[None,False,True,1], 'coordinator':[None,False,True,1]}

def observe(rows,reference): pass

def summary(reply):
    def clean(value):
        if hasattr(value,'items'):
            out={key:clean(v) for key,v in value.items()}
            if 'uuid' in out and set(out).issubset({'uuid','readOnly'}): out['uuid']=Binary(bytes(16),4)
            if 'id' in out and ('firstBatch' in out or 'nextBatch' in out):out['id']=Int64(bool(out['id']))
            return {key:out[key] for key in sorted(out)}
        if isinstance(value,list):return [clean(v) for v in value]
        return value
    result=clean(reply)
    if 'maxWireVersion' in result:
        result={key:result[key] for key in ['ok','minWireVersion','maxWireVersion','isWritablePrimary','maxBsonObjectSize','maxMessageSizeBytes','maxWriteBatchSize']}
    result.pop('millis',None)
    return BSON.encode(result).hex()

def requests():
    for name in ['hello','ping','find','insert','listCollections','count','distinct','dataSize','missingCommand']:
        base={'hello':{'hello':1},'ping':{'ping':1},'find':{'find':'rows','batchSize':0},'insert':{'insert':'rows','documents':[{'_id':100}]},'listCollections':{'listCollections':1},'count':{'count':'rows'},'distinct':{'distinct':'rows','key':'_id'},'dataSize':{'dataSize':'session_meta.rows'},'missingCommand':{'missingCommand':1}}[name]
        for field,vs in fields.items():
            for i,value in enumerate(vs):
                for use_session in ([False,True] if field!='lsid' else [False]):
                    yield [name,field,i,use_session],{**base,**({'lsid':{'id':a}} if use_session else {}),field:value}

def session_metadata(addresses,client):
    expected=None
    for address in reversed(addresses):
        actual,labels,captures=[],[],[]
        with client(address) as connection:
            connection.drop_database('session_meta')
            connection.session_meta.rows.insert_many([{'_id':i} for i in range(5)])
            for label,command in requests():
                reply=raw_command(address,'session_meta',command)
                value=summary(reply);actual.append(value);labels.append(label)
                captures.append({'case':label,'database':'session_meta','command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'summary':value})
            stored=list(connection.session_meta.rows.find().sort('_id',1))
            connection.drop_database('session_meta')
        observe(captures,expected is None);compare(actual,expected,labels);expected=actual
        assert stored==[{'_id':i} for i in [0,1,2,3,4,100]], stored
    return len(actual)
