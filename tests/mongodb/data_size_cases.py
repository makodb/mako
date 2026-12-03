"""dataSize command replies, range semantics and validation over local data."""
from bson import BSON, Decimal128, Int64, Timestamp, MinKey, MaxKey
from aggregate_cases import compare
from bulk_write_cases import raw_command, canonical
from database_stats_cases import stored

def observe(rows,reference):pass
def summary(reply):
    if not reply.get('ok'):return canonical(reply)
    if 'size' not in reply:return canonical(reply)
    for key in ['size','numObjects','millis']:
        assert isinstance(reply[key],Int64) and reply[key]>=0,(key,dict(reply))
    for key in ['estimate','maxReached']:
        if key in reply:assert type(reply[key]) is bool
    return canonical({k: Int64(0) if k=='millis' else reply[k] for k in reply})

def setup(connection,state):
    name='data_size_'+state;connection.drop_database(name);db=connection[name]
    if state in ['empty','populated']:
        db.create_collection('rows')
    if state=='populated':
        db.rows.insert_many([{'_id':i,'n':i,'s':'λ'*(i+1)} for i in range(5)])
        db.rows.create_index('n',name='n_1')
    return db

def requests(namespace):
    yield ['default'],{'dataSize':namespace}
    for value in [None,1,False,[],{},'', 'rows', '.rows','a.', 'a..rows','a.rows\0x','a$b.rows','a.a$b','bad db.rows']:
        yield ['command',repr(value)],{'dataSize':value}
    for name in ['dataSize','datasize']:
        for extra in [{},{'apiVersion':'1'},{'apiVersion':'1','apiStrict':True},{'apiVersion':'1','apiDeprecationErrors':True}]:
            yield ['alias',name,extra],{name:namespace,**extra}
    fields={
        'estimate':[None,False,True,0,1,-1,0.5,Decimal128('NaN'),Decimal128('1.5'),'x',[],{}],
        'maxSize':[None,False,0,-1,1,34,35,100,10000,1.5,Decimal128('1.5'),Decimal128('2.5'),Int64(9223372036854775807),float('nan'),float('inf'),-float('inf'),'x',[],{}],
        'maxObjects':[None,False,0,-1,1,2,4,5,6,1.5,Decimal128('1.5'),Decimal128('2.5'),Int64(9223372036854775807),float('nan'),float('inf'),-float('inf'),'x',[],{}],
        'min':[None,1,[],{}, {'n':1}], 'max':[None,1,[],{}, {'n':4}],
        'keyPattern':[None,1,[],{}, {'n':1},{'missing':1},{'n':-1},{'n':0},{'n':True}],
        'readConcern':[None,1,{}, {'level':'local'},{'level':'majority'},{'level':'available'},{'level':'snapshot'},{'level':'linearizable'},{'level':'unknown'},{'afterClusterTime':Timestamp(1,1)}],
        'writeConcern':[None,1,{}, {'w':1}],
        # Exercise Decimal truncation without requiring completion within one millisecond.
        'maxTimeMS':[None,-1,0,1.5,Decimal128('60001.5'),5000],
        'help':[True,False,1,'x',None], 'unknown':[1], 'collation':[{}], 'comment':[{'note':1}],
        '$readPreference':[None,{}, {'mode':'primary'},{'mode':'secondary'}],
    }
    for field,values in fields.items():
        for i,value in enumerate(values):yield [field,i],{'dataSize':namespace,field:value}
    ranges=[
        ({},{}), ({'n':1},{}), ({},{'n':4}), ({'n':1},{'n':4}),
        ({'n':4},{'n':1}), ({'n':1},{'n':1}), ({'_id':1},{'_id':4}),
        ({'n':MinKey()},{'n':MaxKey()}), ({'missing':1},{'missing':4}),
        ({'n':1},{'wrong':4}), ({'n':1,'extra':0},{'n':4,'extra':1}),
        ({'n':1},{'n':4,'extra':1}), ({'n':[1]},{'n':[4]}),
    ]
    for i,(lower,upper) in enumerate(ranges):
        for estimate in [False,True]:
            yield ['range',i,estimate],{'dataSize':namespace,'min':lower,'max':upper,'estimate':estimate}
    for pattern in [{'n':1},{'n':-1},{'n':0},{'n':True},{'n':'hashed'},{'_id':1},{'n':1,'s':1},{'missing':1}]:
        yield ['pattern',repr(pattern)],{'dataSize':namespace,'min':{'n':1},'max':{'n':4},'keyPattern':pattern}
    for estimate in [False,True]:
        for limit in [{'maxSize':50},{'maxObjects':1},{'maxObjects':-1},{'maxSize':50,'maxObjects':1}]:
            yield ['limited_range',estimate,limit],{'dataSize':namespace,'min':{'n':0},'max':{'n':4},'estimate':estimate,**limit}

def data_size(addresses,client):
    expected=None
    for address in reversed(addresses):
        actual,labels,captures=[],[],[]
        with client(address) as connection:
            for state in ['absent','empty','populated']:
                db=setup(connection,state);before=stored(db)
                for label,command in requests(db.name+'.rows'):
                    reply=raw_command(address,db.name,command);value=summary(reply)
                    if label==['default'] and reply.get('ok'):
                        rows=before.get('rows',{}).get('rows',[])
                        assert reply['numObjects']==len(rows)
                        assert reply['size']==sum(len(bytes.fromhex(row)) for row in rows)
                    captures.append({'state':state,'case':label,'database':db.name,'command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'summary':value})
                    actual.append(value);labels.append([state,label])
                after=stored(db);assert after==before
                actual.append(after);labels.append([state,'unchanged'])
                captures.append({'state':state,'case':['unchanged'],'state_data':after})
                connection.drop_database(db.name)
        observe(captures,expected is None);compare(actual,expected,labels);expected=actual
    return len(actual)
