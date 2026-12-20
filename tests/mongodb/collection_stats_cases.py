"""Collection statistics: exact logical BSON, engine-specific physical sizes."""
from bson import BSON, Decimal128, Int64, Timestamp
from aggregate_cases import compare
from bulk_write_cases import raw_command, canonical
from database_stats_cases import stored

STATES=['absent_database','absent_collection','empty','populated']
PHYSICAL=['storageSize','freeStorageSize','totalSize','totalIndexSize']
def observe(rows, reference): pass

def summary(reply):
    if not reply.get('ok') or 'ns' not in reply:return canonical(reply)
    if 'timeseries' in reply:
        series = reply['timeseries']
        assert 'count' not in reply and 'avgObjSize' not in reply
        assert type(series['bucketCount']) in (int,Int64) and series['bucketCount'] >= 0
        assert ('avgBucketSize' in series) == (series['bucketCount'] != 0)
        if series['bucketCount'] and reply['scaleFactor'] == 1:
            assert series['avgBucketSize'] == reply['size'] // series['bucketCount']
        assert reply['nindexes'] == len(reply['indexSizes'])
    else:
        assert type(reply['count']) in (int,Int64) and reply['count'] >= 0
    for key in ['size','numOrphanDocs','nindexes','scaleFactor']:
        assert type(reply[key]) in [int,Int64] and reply[key]>=0,(key,dict(reply))
    for key in PHYSICAL:
        if key in reply: assert type(reply[key]) in [int,Int64] and reply[key]>=0,(key,dict(reply))
    if 'avgObjSize' in reply:assert type(reply['avgObjSize']) is int and reply['avgObjSize']>=0
    assert isinstance(reply['indexDetails'],dict) or hasattr(reply['indexDetails'],'raw')
    assert all(type(v) in [int,Int64] and v>=0 for v in reply['indexSizes'].values())
    # Sizes are integer scaled independently, so summed floors can differ by one.
    assert 0<=reply['totalSize']-reply['storageSize']-reply['totalIndexSize']<=1
    assert 0<=reply['totalIndexSize']-sum(reply['indexSizes'].values())<=len(reply['indexSizes'])
    if 'freeStorageSize' in reply:assert reply['freeStorageSize']<=reply['storageSize']
    normalized={k:reply[k] for k in reply if k!='wiredTiger'}
    for key in PHYSICAL:
        if key in normalized:normalized[key]=0
    normalized['indexDetails']={}
    normalized['indexSizes']={k:0 for k in reply['indexSizes']}
    return canonical(normalized)

def setup(connection,state):
    name='collection_stats_'+state;connection.drop_database(name);db=connection[name]
    if state=='absent_collection':db.create_collection('other')
    if state=='empty':db.create_collection('rows')
    if state=='populated':
        db.rows.insert_many([{'_id':1,'n':2,'text':'hello'},{'_id':2,'n':4,'values':[None,'λ',3]}])
        db.rows.create_index('n',name='n_1')
    return db

def requests():
 yield ['default'], {'collStats':'rows'}
 for value in [None,False,0,1,[],{},'', '.rows','x.y','a$b','system.x','λ','rows\0x']:
  yield ['command',repr(value)],{'collStats':value}
 for command in ['collstats','collStats']:
  for extra in [{},{'apiVersion':'1'},{'apiVersion':'1','apiStrict':True},{'apiVersion':'1','apiDeprecationErrors':True}]:
   yield ['alias',command,extra],{command:'rows',**extra}
 fields={
 'scale':[None,False,True,0,-1,0.49,0.5,0.51,1.5,2.5,1024,1023.999,Int64(2147483648),Int64(9007199254740993),Int64(9223372036854775807),float('nan'),float('inf'),-float('inf'),Decimal128('NaN'),Decimal128('Infinity'),Decimal128('1.5'),Decimal128('2.5'),'x',[],{}],
 'verbose':[None,False,True,0,1,-1,0.5,Decimal128('0.5'),'x',[],{}],
 'numericOnly':[None,False,True,0,1,'x',[],{}],
 'indexDetails':[None,False,True,0,1,'x',[],{}],
 'indexDetailsKey':[{}, {'n':1}], 'indexDetailsName':['n_1'],
 'validationLevel':[None,'off','strict','moderate','unknown',1,{}],
 'readConcern':[None,1,{}, {'level':'local'},{'level':'majority'},{'level':'available'},{'level':'snapshot'},{'level':'linearizable'},{'level':'unknown'},{'afterClusterTime':Timestamp(1,1)}],
 'writeConcern':[None,1,{}, {'w':1},{'w':2}],
 # Exercise Decimal truncation without requiring completion within one millisecond.
 'maxTimeMS':[None,0,-1,1.5,Decimal128('60001.5'),'x',5000],
 'help':[True,False,1,'x',None],
 'unknown':[1], 'collation':[{}], 'freeStorage':[True], 'comment':[{'note':'x'}],
 '$readPreference':[None,{}, {'mode':'primary'},{'mode':'secondary'}],
 }
 for field,values in fields.items():
  for i,value in enumerate(values):yield [field,i],{'collStats':'rows',field:value}

def collection_stats(addresses, client):
    expected=None
    for address in reversed(addresses):
        actual,labels,captures=[],[],[]
        with client(address) as connection:
            for state in STATES:
                db=setup(connection,state);before=stored(db)
                for label,command in requests():
                    reply=raw_command(address,db.name,command);value=summary(reply)
                    if label==['default'] and reply.get('ok'):
                        rows=before.get('rows',{}).get('rows',[]);size=sum(len(bytes.fromhex(row)) for row in rows)
                        assert reply['count']==len(rows) and reply['size']==size
                        assert reply.get('avgObjSize',0)==(size//len(rows) if rows else 0)
                        assert set(reply['indexSizes'])==({'_id_','n_1'} if state=='populated' else {'_id_'} if state=='empty' else set())
                    captures.append({'state':state,'case':label,'database':db.name,'command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'summary':value})
                    actual.append(value);labels.append([state,label])
                after=stored(db);assert after==before
                captures.append({'state':state,'case':['unchanged'],'state_data':after})
                actual.append(after);labels.append([state,'unchanged'])
                connection.drop_database(db.name)
        observe(captures,expected is None);compare(actual,expected,labels);expected=actual
    return len(actual)
