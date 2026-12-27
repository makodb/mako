"""Transaction-ending failures attach sessions only after typed validation."""
from bson import BSON, Binary, Int64
from pymongo import monitoring
from pymongo.errors import OperationFailure
from bulk_write_cases import raw_command
from session_metadata_cases import uid


def observe(rows, reference): pass


def transaction_session_effects(addresses, client):
    expected = None
    for address in reversed(addresses):
        actual = []; captures = []
        def command(database, value):
            reply = raw_command(address, database, value)
            captures.append({'database':database,'command':BSON.encode(value).hex(),'reply':reply.raw.hex()})
            return reply
        for name in ['commitTransaction', 'abortTransaction']:
            cases = [
                ('admin', {}, 125),
                ('sample', {}, 13),
                ('admin', {'help':True}, None),
                ('admin', {'recoveryToken':False}, 14),
                ('admin', {'unexpected':1}, 40415),
                ('admin', {'apiVersion':'2'}, 322),
                ('admin', {'txnNumber':'bad'}, 14),
                ('admin', {'txnNumber':Int64(1),'autocommit':False}, 20),
                ('admin', {'autocommit':False}, 72),
                ('admin', {'writeConcern':{'w':2}}, 2),
                ('admin', {'readConcern':{'unknown':1}}, 40415),
                ('admin', {'maxTimeMS':-1}, 2),
                ('a.b', {}, 73),
                ('a b', {}, 73),
            ]
            for index, (database, fields, code) in enumerate(cases):
                sid = {'id':Binary(bytes([232, index])+bytes(14), 4)}
                assert command('admin', {'endSessions':[sid]})['ok']
                reply = command(database, {name:1,'lsid':sid,**fields})
                assert reply.get('code') == code, (name, index, dict(reply))
                assert command('admin', {'refreshLogicalSessionCacheNow':1})['ok']
                stored = command('config', {'find':'system.sessions','filter':{'_id':{'id':sid['id'],'uid':uid}}})
                assert stored['ok']
                actual.append([name,index,reply.raw.hex(),bool(stored['cursor']['firstBatch'])])
                assert command('admin', {'endSessions':[sid]})['ok']
                assert command('admin', {'refreshLogicalSessionCacheNow':1})['ok']
        observe(captures, expected is None)
        if expected is not None: assert actual == expected, (actual, expected)
        expected = actual
    return len(actual)


class Commands(monitoring.CommandListener):
    def __init__(self): self.started_events = []; self.failures = []
    def started(self, event): self.started_events.append((event.command_name, dict(event.command)))
    def succeeded(self, event): pass
    def failed(self, event): self.failures.append((event.command_name, dict(event.failure)))


def transaction_driver(addresses, client):
    expected = None
    for address in reversed(addresses):
        events = Commands(); actual = []; captures = []
        with client(address, event_listeners=[events]) as connection:
            db = connection.transaction_driver
            connection.drop_database(db.name)
            db.rows.insert_one({'_id':0})
            with connection.start_session() as session:
                for name in ['commitTransaction','abortTransaction']:
                    for database, fields, code in [('admin',{},125), ('sample',{},13),
                            ('admin',{'recoveryToken':{'recoveryShardId':'shard0'}},125),
                            ('admin',{'apiVersion':'1','apiStrict':True},125)]:
                        try:
                            connection[database].command({name:1,**fields}, session=session)
                            raise AssertionError('transaction-ending command succeeded without a transaction')
                        except OperationFailure as error:
                            assert error.code == code, error.details
                            actual.append(dict(error.details))
                for ending in ['commitTransaction','abortTransaction']:
                    session.start_transaction()
                    try:
                        db.rows.insert_one({'_id':1}, session=session)
                        raise AssertionError('standalone accepted transactional write')
                    except OperationFailure as error:
                        assert error.code == 20
                    before = len(events.failures)
                    if ending == 'commitTransaction':
                        try:
                            session.commit_transaction()
                            raise AssertionError('standalone committed a transaction')
                        except OperationFailure as error:
                            assert error.code == 20
                    else:
                        session.abort_transaction()
                    failed = [reply for name, reply in events.failures[before:] if name == ending]
                    assert failed and all(reply['code'] == 20 for reply in failed), failed
                    actual.append([ending, failed])
                    request = next(command for name, command in reversed(events.started_events) if name == ending)
                    assert request['lsid'] == session.session_id and isinstance(request['txnNumber'], Int64)
                    assert request['autocommit'] is False
                assert list(db.rows.find()) == [{'_id':0}]
                actual.append('rejected transactions preserved data')
            connection.drop_database(db.name)
        for name, command in events.started_events:
            captures.append({'event':name,'command':BSON.encode(command).hex()})
        observe(captures, expected is None)
        if expected is not None: assert actual == expected, (actual, expected)
        expected = actual
    return len(actual)
