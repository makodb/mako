"""An empty upsert selection must progress while another collection is written."""
from concurrent.futures import ThreadPoolExecutor
from threading import Event
from time import monotonic, sleep
from bson import BSON
from bulk_write_cases import raw_command, canonical


def observe(rows, reference): pass


def upsert_unrelated_write_progress(addresses, client):
    database = 'upsert_progress'
    commands = [
        (database, {'update':'rows', 'ordered':False, 'updates':[
            {'q':{'_id':-1}, 'u':{'$inc':{'n':1}}},
            {'q':{'_id':9}, 'hint':{'$natural':1}, 'u':{'$inc':{'n':1}}, 'multi':True, 'upsert':True},
            {'q':{'_id':99}, 'u':{'$set':{'later':True}}, 'upsert':True}]}),
        (database, {'update':'rows', 'updates':[
            {'q':{'_id':19}, 'hint':{'$natural':1}, 'u':{'$inc':{'n':1}}, 'upsert':True}]}),
        (database, {'findAndModify':'rows', 'query':{'_id':29}, 'hint':{'$natural':1},
            'update':{'$inc':{'n':1}}, 'upsert':True, 'new':True}),
        ('admin', {'bulkWrite':1, 'errorsOnly':False, 'nsInfo':[{'ns':database+'.rows'}],
            'ops':[{'update':0, 'filter':{'_id':39}, 'hint':{'$natural':1},
                'updateMods':{'$inc':{'n':1}}, 'multi':True, 'upsert':True}]}),
    ]
    expected = None
    for address in reversed(addresses):
        captures = []; actual = []
        reference = expected is None
        try:
            for index, (command_database, command) in enumerate(commands):
                assert raw_command(address, database, {'dropDatabase':1})['ok']
                assert raw_command(address, database, {'insert':'rows',
                    'documents':[{'_id':n,'n':3} for n in range(100,1100)]})['ok']
                assert raw_command(address, database, {'insert':'noise','documents':[{'_id':1,'ticks':0}]})['ok']
                stop = Event(); ready = Event(); writes = []
                def noise():
                    while not stop.is_set():
                        reply = raw_command(address, database, {'update':'noise',
                            'updates':[{'q':{'_id':1},'u':{'$inc':{'ticks':1}}}]})
                        assert reply['ok'] and 'writeErrors' not in reply, dict(reply)
                        writes.append(monotonic())
                        if len(writes) >= 2: ready.set()
                        stop.wait(.005)
                with ThreadPoolExecutor(max_workers=2) as executor:
                    background = executor.submit(noise)
                    try:
                        assert ready.wait(10), 'unrelated writer did not become ready'
                        started = monotonic()
                        pending = executor.submit(raw_command, address, command_database, command)
                        until = started + 8
                        while monotonic() < until and not pending.done(): sleep(.01)
                        completed = pending.done()
                        assert not background.done(), 'unrelated writer stopped before observation'
                    finally:
                        stop.set()
                        background.result(timeout=30)
                    reply = pending.result(timeout=60)
                stored = raw_command(address, database, {'find':'rows','filter':{'_id':{'$lt':100}},'sort':{'_id':1}})
                captures.append({'case':index, 'command':BSON.encode(command).hex(),
                    'reply':reply.raw.hex(), 'stored':stored.raw.hex(),
                    'completed_while_writer_running':completed, 'elapsed':monotonic()-started,
                    'unrelated_writes':len(writes), 'writes_after_start':sum(t>=started for t in writes)})
                assert completed, ('upsert was starved by unrelated writes', index, captures[-1])
                assert reply['ok'] and 'writeErrors' not in reply, (index, dict(reply))
                documents = [dict(row) for row in stored['cursor']['firstBatch']]
                wanted = ([{'_id':9,'n':1},{'_id':99,'later':True}] if index == 0
                    else [{'_id':9+10*index,'n':1}])
                assert documents == wanted, (index, documents)
                if index == 3: assert reply['nErrors'] == 0 and reply['nUpserted'] == 1, dict(reply)
                actual.append([canonical(reply), documents])
        finally:
            raw_command(address, database, {'dropDatabase':1})
            observe(captures, reference)
        if expected is not None: assert actual == expected, (actual, expected)
        expected = actual
    return len(actual)
