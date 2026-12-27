"""Session activity is observable even when later command execution fails.

This matrix compares activity and stored identity, not the command's separately
tracked unsupported generic options or diagnostics.
"""
import itertools
from bson import BSON,Binary,Int64
from bulk_write_cases import raw_command
from session_metadata_cases import uid


def observe(rows,reference):pass

bases=[{'find':'rows'},{'find':1},{'find':'rows','filter':1},{'insert':'rows','documents':[{'_id':1}]},{'insert':'rows','documents':1},{'insert':'rows','documents':[{'_id':1,'bad':[1]}]}, {'count':'rows'},{'count':1},{'distinct':'rows','key':'a'},{'aggregate':'rows','pipeline':[],'cursor':{}},{'listCollections':1},{'listIndexes':'rows'},{'dbStats':1},{'collStats':'rows'},{'dataSize':'activity.rows'},{'createIndexes':'rows','indexes':[{'key':{'n':1},'name':'n'}]},{'drop':'missing'},{'startSession':1},{'endSessions':[]},{'refreshSessions':[]},{'ping':1},{'hello':1},{'unknownCommand':1}]
variants=[{}, {'help':True},{'unknown':1},{'readConcern':{'level':'majority'}},{'writeConcern':{'w':1}},{'maxTimeMS':-1},{'apiVersion':'1','apiStrict':True}]

def session_activity(addresses,client):
    expected=None
    for address in reversed(addresses):
        actual=[];captures=[]
        raw_command(address,'activity',{'insert':'rows','documents':[{'_id':0,'n':1}]})
        for number,(base,variant) in enumerate(itertools.product(bases,variants)):
            sid=Binary(number.to_bytes(16,'big'),4)
            command={**base,**variant,'lsid':{'id':sid}}
            reply=raw_command(address,'activity',command)
            flushed=raw_command(address,'admin',{'refreshLogicalSessionCacheNow':1});assert flushed['ok'],dict(flushed)
            found=raw_command(address,'config',{'find':'system.sessions','filter':{'_id.id':sid}})
            rows=found['cursor']['firstBatch'];assert len(rows)<=1
            if rows:assert rows[0]['_id'].raw==BSON.encode({'id':sid,'uid':uid})
            captures.append({'case':number,'command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'records':found.raw.hex()})
            actual.append(bool(rows))
        observe(captures,expected is None)
        if expected is not None:
            differences=[(n,value,expected[n]) for n,value in enumerate(actual) if value!=expected[n]]
            assert not differences,differences
        expected=actual
        raw_command(address,'activity',{'dropDatabase':1})
    return len(actual)
