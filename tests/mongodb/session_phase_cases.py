"""Command-order checks for session metadata."""
from bson import BSON,Int64
import itertools
from session_metadata_cases import a,summary
from aggregate_cases import compare
from bulk_write_cases import raw_command
options=[('lsid_type',{'lsid':1}),('lsid_missing',{'lsid':{}}),('lsid_child',{'lsid':{'id':a,'txnUUID':a}}),('txn_type',{'txnNumber':0}),('txn',{'txnNumber':Int64(0)}),('auto',{'autocommit':False}),('start',{'startTransaction':True}),('api_type',{'apiVersion':1}),('api_strict',{'apiVersion':'1','apiStrict':True}),('rc_type',{'readConcern':1}),('rc_level',{'readConcern':{'level':'unknown'}}),('wc_type',{'writeConcern':1}),('w0',{'writeConcern':{'w':0}}),('help',{'help':True}),('unknown',{'unknown':1}),('rp',{'$readPreference':{}}),('deadline',{'maxTimeMS':-1})]

def observe(rows,reference):pass

def requests():
    for base in [{'ping':1},{'find':'rows'},{'insert':'rows','documents':[{'_id':1}]},{'count':'rows'},{'distinct':'rows','key':'_id'},{'dataSize':'session_phase.rows'},{'missingCommand':1}]:
        for (n1,a1),(n2,a2) in itertools.combinations(options,2):
            if not (n1 in ['lsid_type','lsid_missing','lsid_child','txn_type','txn','auto','start'] or n2 in ['lsid_type','lsid_missing','lsid_child','txn_type','txn','auto','start']):continue
            for reverse in [False,True]:
                fields=[a2,a1] if reverse else [a1,a2]
                yield [next(iter(base)),n1,n2,reverse],{**base,**fields[0],**fields[1]}

def session_phases(addresses,client):
    expected=None
    for address in reversed(addresses):
        actual,labels,captures=[],[],[]
        with client(address) as connection:
            connection.drop_database('session_phase')
            for label,command in requests():
                reply=raw_command(address,'session_phase',command)
                value=summary(reply);actual.append(value);labels.append(label)
                captures.append({'case':label,'database':'session_phase','command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'summary':value})
            assert list(connection.session_phase.rows.find())==[]
            connection.drop_database('session_phase')
        observe(captures,expected is None);compare(actual,expected,labels);expected=actual
    return len(actual)
