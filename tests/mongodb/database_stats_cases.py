"""Database statistics over exact stored BSON and engine-specific disk data."""
from bson import BSON, Decimal128, Int64, Timestamp
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command, canonical
import math

PHYSICAL = ['storageSize','freeStorageSize','indexSize','indexFreeStorageSize',
            'totalSize','totalFreeStorageSize','fsUsedSize','fsTotalSize']
STATES = ['absent','opened_empty','empty_collection','populated']

def observe(rows, reference): pass

def summary(reply, exists):
    if not reply.get('ok') or 'db' not in reply: return canonical(reply)
    for key in ['collections','views','objects','indexes','scaleFactor']:
        assert isinstance(reply[key], Int64), (key, dict(reply))
    for key in ['avgObjSize','dataSize'] + [key for key in PHYSICAL if key in reply]:
        assert type(reply[key]) is float and math.isfinite(reply[key]) and reply[key] >= 0, (key,dict(reply))
    assert math.isclose(reply['totalSize'],reply['storageSize']+reply['indexSize'],rel_tol=1e-12,abs_tol=1e-12)
    if 'freeStorageSize' in reply:
        assert math.isclose(reply['totalFreeStorageSize'],reply['freeStorageSize']+reply['indexFreeStorageSize'],rel_tol=1e-12,abs_tol=1e-12)
        assert reply['freeStorageSize'] <= reply['storageSize'] and reply['indexFreeStorageSize'] <= reply['indexSize']
    assert reply['fsUsedSize'] <= reply['fsTotalSize']
    if exists: assert reply['fsTotalSize'] > 0, dict(reply)
    else: assert reply['fsTotalSize'] == reply['fsUsedSize'] == 0, dict(reply)
    return canonical({key: 0.0 if key in PHYSICAL else reply[key] for key in reply})

def setup(connection, state):
    name='database_stats_'+state;db=connection[name]
    connection.drop_database(name)
    if state=='opened_empty':db.rows.insert_one({'_id':1});db.rows.drop()
    if state=='empty_collection':db.create_collection('empty')
    if state=='populated':
        db.create_collection('empty')
        db.rows.insert_many([{'_id':1,'n':2,'text':'hello'},{'_id':2,'n':4,'values':[None,'λ',3]}])
        db.rows.create_index('n',name='n_1')
        db.extra.insert_one({'_id':3,'n':Int64(7)})
    return db

def stored(db):
    codec=CodecOptions(document_class=RawBSONDocument)
    return {name: {'rows':[row.raw.hex() for row in db[name].with_options(codec_options=codec).find().sort('_id',1)],
                   'indexes':[BSON.encode(dict(spec)).hex() for spec in db[name].list_indexes()]}
            for name in sorted(db.list_collection_names())}

def requests():
 yield ['default'], {'dbStats':1}
 for value in [None,False,0,1,2,'x',[],{}]:yield ['command',repr(value)],{'dbStats':value}
 fields={
 'scale':[None,False,True,0,-1,0.5,1.5,1024,1023.999,Int64(2147483648),Int64(9223372036854775807),float('nan'),float('inf'),-float('inf'),Decimal128('NaN'),Decimal128('Infinity'),Decimal128('1.5'),'x',[],{}],
 'freeStorage':[None,False,True,0,1,-1,0.5,Decimal128('0.5'),'x',[],{}],
 'readConcern':[None,1,{}, {'level':'local'},{'level':'majority'},{'level':'available'},{'level':'snapshot'},{'level':'linearizable'},{'level':'unknown'},{'afterClusterTime':Timestamp(1,1)}],
 'writeConcern':[None,1,{}, {'w':1},{'w':2}],
 # Exercise Decimal truncation without requiring completion within one millisecond.
 'maxTimeMS':[None,0,-1,1.5,Decimal128('60001.5'),'x',5000],
 'help':[True,False,1,'x',None],
 'unknown':[1], 'collation':[{}], 'filter':[{}], 'comment':[{'note':'x'}],
 '$readPreference':[None,{}, {'mode':'primary'},{'mode':'secondary'}],
 }
 for field,values in fields.items():
  for i,value in enumerate(values):yield [field,i],{'dbStats':1,field:value}
 for extra in [{'apiVersion':'1'},{'apiVersion':'1','apiStrict':True},{'apiVersion':'1','apiDeprecationErrors':True}]:yield ['api',extra],{'dbStats':1,**extra}

def database_stats(addresses, client):
    expected=None
    for address in reversed(addresses):
        actual,labels,captures=[],[],[]
        with client(address) as connection:
            for state in STATES:
                db=setup(connection,state);before=stored(db)
                for label,command in requests():
                    reply=raw_command(address,db.name,command)
                    value=summary(reply,state!='absent')
                    if label==['default'] and reply.get('ok'):
                        count=sum(len(value['rows']) for value in before.values())
                        size=sum(len(bytes.fromhex(row)) for value in before.values() for row in value['rows'])
                        assert reply['objects']==count and reply['dataSize']==size
                        assert reply['avgObjSize']==(size/count if count else 0.0)
                        assert reply['collections']==len(before) and reply['views']==0
                        assert reply['indexes']==sum(len(value['indexes']) for value in before.values())
                    captures.append({'state':state,'case':label,'database':db.name,'command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'summary':value})
                    actual.append(value);labels.append([state,label])
                after=stored(db);assert after==before
                captures.append({'state':state,'case':['unchanged'],'state_data':after})
                actual.append(after);labels.append([state,'unchanged'])
                connection.drop_database(db.name)
        observe(captures,expected is None);compare(actual,expected,labels);expected=actual
    return len(actual)
