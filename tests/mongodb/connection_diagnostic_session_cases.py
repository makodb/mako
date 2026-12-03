"""Session attachment and actual PyMongo diagnostic command behavior."""
from bson import BSON,Binary,Int64
from pymongo.errors import OperationFailure
from transaction_command_session_cases import Commands
from connection_diagnostic_cases import normalize
from bulk_write_cases import raw_command
from session_metadata_cases import uid


def observe(rows,reference): pass


def connection_diagnostic_sessions(addresses,client):
    expected=None
    for address in reversed(addresses):
        actual=[];captures=[]
        def command(database,value):
            reply=raw_command(address,database,value)
            captures.append({'database':database,'command':BSON.encode(value).hex(),'reply':reply.raw.hex()})
            return reply
        for name in ['buildInfo','buildinfo','connectionStatus']:
            cases=[('admin',{}),('sample',{}),('admin',{'help':True}),('admin',{'showPrivileges':True}),
                   ('admin',{'showPrivileges':'bad'}),('admin',{'unknown':1}),('admin',{'apiVersion':'2'}),
                   ('admin',{'txnNumber':Int64(1)}),('admin',{'autocommit':False}),
                   ('admin',{'readConcern':{'unknown':1}}),('admin',{'writeConcern':{'w':2}}),
                   ('admin',{'maxTimeMS':-1}),('a.b',{}),('a b',{})]
            for index,(database,fields) in enumerate(cases):
                sid={'id':Binary(bytes([236,index])+bytes(14),4)}
                assert command('admin',{'endSessions':[sid]})['ok']
                reply=command(database,{name:1,'lsid':sid,**fields})
                assert command('admin',{'refreshLogicalSessionCacheNow':1})['ok']
                stored=command('config',{'find':'system.sessions','filter':{'_id':{'id':sid['id'],'uid':uid}}})
                assert stored['ok']
                actual.append([name,index,normalize(reply.raw,expected is None),bool(stored['cursor']['firstBatch'])])
                assert command('admin',{'endSessions':[sid]})['ok']
                assert command('admin',{'refreshLogicalSessionCacheNow':1})['ok']
        observe(captures,expected is None)
        if expected is not None:assert actual==expected,[(a,e) for a,e in zip(actual,expected) if a!=e]
        expected=actual
    return len(actual)


def connection_diagnostic_driver(addresses,client):
    expected=None
    for address in reversed(addresses):
        events=Commands();actual=[]
        with client(address,event_listeners=[events]) as connection:
            actual.append(normalize(BSON.encode(connection.server_info()),expected is None))
            with connection.start_session() as session:
                for name in ['buildInfo','buildinfo','connectionStatus']:
                    for fields in [{},{'help':True},{'showPrivileges':True},{'apiVersion':'1','apiStrict':True},
                                   {'writeConcern':{'w':1}},{'readConcern':{'level':'majority'}}]:
                        try:reply=connection.diagnostic_driver.command({name:1,**fields},session=session)
                        except OperationFailure as error:reply=error.details
                        actual.append(normalize(BSON.encode(reply),expected is None))
                    request=next(request for event,request in reversed(events.started_events) if event==name)
                    assert request['lsid']==session.session_id
                    assert 'txnNumber' not in request and 'autocommit' not in request
                session.start_transaction()
                try:
                    connection.admin.command({'connectionStatus':1},session=session)
                    raise AssertionError('transactional diagnostic succeeded')
                except OperationFailure as error:
                    assert error.code==263,error.details
                    actual.append(normalize(BSON.encode(error.details),expected is None))
                finally:session.abort_transaction()
        observe([{'event':name,'command':BSON.encode(command).hex()} for name,command in events.started_events],expected is None)
        if expected is not None:assert actual==expected,(actual,expected)
        expected=actual
    return len(actual)
