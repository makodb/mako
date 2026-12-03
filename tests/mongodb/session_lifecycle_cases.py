"""Logical session lifecycle requests, compared as complete command replies."""
import itertools
from bson import BSON,Binary,Int64,Decimal128
from session_metadata_cases import a,b,uid,summary
from bulk_write_cases import raw_command
from aggregate_cases import compare


def observe(rows,reference):pass

def lifecycle_requests(test_commands=True):
 for name in ['startSession','endSessions','refreshSessions','refreshLogicalSessionCacheNow']:
  if name=='refreshLogicalSessionCacheNow' and not test_commands:continue
  base={name:1 if name in ['startSession','refreshLogicalSessionCacheNow'] else [{'id':a}]}
  for value in [None,False,0,1,Int64(1),1.5,Decimal128('1'),'x',{},[],[None],[1],[{}],[{'id':None}],[{'id':'x'}],[{'id':Binary(b'a',4)}],[{'id':a}],[{'id':a},{'id':a}],[{'id':a,'uid':uid}],[{'id':a,'uid':Binary(b'a'*32)}],[{'id':a,'txnNumber':Int64(1)}],[{'id':a,'txnUUID':b}],[{'id':a,'txnUUID':b,'txnNumber':Int64(1)}]]:
   yield [name,'parameter',repr(value)],{name:value},'session_lifecycle'
  options={'unknown':[None,1], 'readConcern':[None,{},1,{'level':'local'},{'level':'majority'},{'afterClusterTime':None}], 'writeConcern':[None,{},1,{'w':0},{'w':1}], 'maxTimeMS':[None,0,-1,1.5,'x'], 'help':[None,False,True,0,1,'x'], 'lsid':[None,{}, {'id':a}], 'txnNumber':[None,Int64(0)], 'autocommit':[None,False,True], 'apiStrict':[False,True], '$readPreference':[{}, {'mode':'secondary'}, {'mode':'primary','tags':[{}]}]}
  for field,values in options.items():
   for number,value in enumerate(values):
    yield [name,field,number],{**base,**({'apiVersion':'1'} if field=='apiStrict' else {}),field:value},'session_lifecycle'
  for database in ['admin','other','', 'bad.db','bad db','bad$db','x'*64]:yield [name,'database',database],base,database
  for help,strict,param in itertools.product([False,True],[False,True],[None,1,[],[{}],[{'id':a,'txnNumber':Int64(1)}]]):
   yield [name,'help_api_param',help,strict,repr(param)],{name:param,'help':help,'apiVersion':'1','apiStrict':strict},'admin'

def normalized(reply):
    if 'id' in reply:
        reply=dict(reply)
        assert set(reply['id'])=={'id'}
        value=reply['id']['id']
        assert isinstance(value,Binary) and value.subtype==4 and len(value)==16
        reply['id']={'id':Binary(bytes(16),4)}
    return summary(reply)


def session_lifecycle_commands(addresses,client,test_commands=True):
    expected=None
    for address in reversed(addresses):
        rows=[];actual=[];labels=[]
        for label,command,database in lifecycle_requests(test_commands):
            reply=raw_command(address,database,command)
            rows.append({'case':label,'database':database,'command':BSON.encode(command).hex(),'reply':reply.raw.hex()})
            labels.append(label);actual.append(normalized(reply))
        observe(rows,expected is None)
        compare(actual,expected,labels);expected=actual
    return len(actual)
