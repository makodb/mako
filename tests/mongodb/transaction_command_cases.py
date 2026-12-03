"""MongoDB 8.0 standalone commit/abort parsing, help and error ordering."""
from itertools import combinations
from datetime import datetime
from bson import BSON,Binary,Int64,Decimal128,Timestamp,ObjectId,Regex,Code,MinKey,MaxKey
from bulk_write_cases import raw_command

sid={'id':Binary(bytes([230])*16,4)}
values=[None,False,True,0,1,Int64(1),1.5,Decimal128('1.5'),'x','',[],{},Binary(b'x'),Timestamp(1,2),datetime(2026,1,1),ObjectId('000000000000000000000001'),Regex('x'),Code('x'),MinKey(),MaxKey()]


def requests():
    cases=[]
    def add(label,db,name,fields=None,value=1):
     cases.append((label,db,{name:value,**(fields or {})}))
    for name in ['commitTransaction','abortTransaction']:
     for db in ['admin','sample']:
      for i,value in enumerate(values):add([name,db,'parameter',i],db,name,value=value)
      for field in ['recoveryToken','commitTimestamp','readConcern','writeConcern','help','maxTimeMS','apiVersion','apiStrict','apiDeprecationErrors','txnNumber','txnRetryCounter','autocommit','startTransaction','startOrContinueTransaction','coordinator','lsid','$readPreference']:
       for i,value in enumerate(values):add([name,db,field,i],db,name,{field:value})
      for token in [{},{'recoveryShardId':None},{'recoveryShardId':'shard0'},{'recoveryShardId':''},{'recoveryShardId':'a\0b'},{'unknown':1},{'unknown':None}]+[{'recoveryShardId':v} for v in values]:
       add([name,db,'token',len(cases)],db,name,{'recoveryToken':token})
      concerns=[{}, {'level':'local'},{'level':'majority'},{'level':'available'},{'level':'linearizable'},{'level':'snapshot'},{'level':'x'},{'unknown':1},{'afterClusterTime':Timestamp(1,1)},{'afterOpTime':{'ts':Timestamp(1,1),'t':Int64(1)}},{'atClusterTime':Timestamp(1,1),'level':'snapshot'}]
      for concern in concerns:add([name,db,'readConcern',len(cases)],db,name,{'readConcern':concern})
      writes=[{}, {'w':0},{'w':1},{'w':2},{'w':'majority'},{'w':'x'},{'w':-1},{'w':True},{'j':True},{'fsync':True},{'j':True,'fsync':True},{'wtimeout':-1},{'unknown':None}]
      for concern in writes:add([name,db,'writeConcern',len(cases)],db,name,{'writeConcern':concern})
      failures=[{'unexpected':1},{'commitTimestamp':'x'},{'recoveryToken':{'unknown':1}},{'lsid':{}},{'txnNumber':Int64(1)},{'lsid':sid,'txnNumber':Int64(1)},{'autocommit':False},{'apiVersion':'2'},{'apiStrict':True},{'readConcern':'x'},{'readConcern':{'unknown':1}},{'writeConcern':'x'},{'maxTimeMS':-1},{'help':'x'},{'$readPreference':{'mode':'x'}}]
      for first,second in combinations(range(len(failures)),2):
       for a,b in [(first,second),(second,first)]:
        add([name,db,'ordering',a,b],db,name,{**failures[a],**failures[b]})
      for fields in failures+[{'lsid':sid},{'writeConcern':{'w':2}},{'readConcern':{'level':'snapshot'}}]:
       add([name,db,'help',len(cases)],db,name,{**fields,'help':True})
      for fields in failures+[{'lsid':sid},{'writeConcern':{'w':2}},{'readConcern':{'level':'snapshot'}}]:
       add([name,db,'session',len(cases)],db,name,{**fields,'lsid':sid,'txnNumber':Int64(1),'autocommit':False})
     for db in ['', 'a.b','a b','a/b','a\\b','a"b','$x','a'*64,'a\0b']:
      for fields in [{},{'help':True},{'unexpected':1},{'lsid':sid,'txnNumber':Int64(1)}]:add([name,db,'database',len(cases)],db,name,fields)
    return cases


def observe(rows, reference): pass


def transaction_commands(addresses, client):
    expected = None
    cases = requests()
    for address in reversed(addresses):
        actual = []; captures = []
        for label, database, command in cases:
            reply = raw_command(address, database, command)
            actual.append(reply.raw.hex())
            captures.append({'case': label, 'database': database,
                'command': BSON.encode({**command, '$db': database}).hex(), 'reply': reply.raw.hex()})
        observe(captures, expected is None)
        if expected is not None:
            differences = [(cases[i], actual[i], expected[i]) for i in range(len(cases)) if actual[i] != expected[i]]
            assert not differences, differences[:10]
        expected = actual
    assert len(cases) == 2700
    return len(cases)
