"""Validation precedence, namespace construction and lock option types."""
from bson import BSON, Decimal128, Int64
from aggregate_cases import compare
from bulk_write_cases import raw_command, canonical
from collection_stats_cases import summary, setup, stored

def observe(rows, reference):pass
def requests():
    extras=[('bad_scale',{'scale':0}),('scale_type',{'scale':False}),('bool_type',{'verbose':1}),
        ('unknown',{'unknown':1}),('level',{'validationLevel':'unknown'}),('help',{'help':True}),
        ('deadline',{'maxTimeMS':-1}),('rc_shape',{'readConcern':1}),('rc_level',{'readConcern':{'level':'unknown'}}),
        ('wc',{'writeConcern':{}}),('api',{'apiVersion':'1','apiStrict':True}),('routing',{'$readPreference':{}})]
    for i,(a,first) in enumerate(extras):
        for b,second in extras[i+1:]:
            for reverse in [False,True]:
                fields=[first,second] if not reverse else [second,first]
                yield [a,b,reverse],{'collStats':'rows',**fields[0],**fields[1]},None
    for value in [None,False,True,0,1,1.5,Decimal128('1'),'x',[],{}]:
        yield ['waitForLock',repr(value)],{'collStats':'rows','waitForLock':value},None
    for name in ['', '.x', 'x\0y', 'a$b']:
        for extra in [{},{'scale':0},{'help':True},{'unknown':1},{'writeConcern':{}},{'apiVersion':'1','apiStrict':True}]:
            yield ['collection',name,extra],{'collStats':name,**extra},None
    for name in ['bad db','bad.db','bad$db','bad/db','bad\\db','bad"db','x'*64]:
        for extra in [{},{'scale':0},{'help':True}]:
            yield ['database',name,extra],{'collStats':'rows',**extra},name
    for value in [None,1,[],{}]:
        for extra in [{'help':True},{'unknown':1},{'scale':0}]:
            yield ['command_type',repr(value),extra],{'collStats':value,**extra},None

def collection_stats_phases(addresses,client):
    expected=None
    for address in reversed(addresses):
        actual,labels,captures=[],[],[]
        try:
            with client(address) as connection:
                db=setup(connection,'populated');before=stored(db)
                for label,command,database in requests():
                    name=database or db.name;reply=raw_command(address,name,command)
                    row={'case':label,'database':name,'command':BSON.encode(command).hex(),'reply':reply.raw.hex()}
                    captures.append(row)
                    if command.get('waitForLock') is False:
                        waited_command={'collStats':'rows','waitForLock':True}
                        waited=raw_command(address,name,waited_command)
                        row.update(waited_command=BSON.encode(waited_command).hex(),waited_reply=waited.raw.hex())
                        full=summary(waited)
                        # Nonblocking lock acquisition can return only the namespace.
                        if set(reply)=={'ns','ok'}:
                            assert canonical(reply)==canonical({'ns':name+'.rows','ok':1.0})
                        else:
                            assert summary(reply)==full
                        value=['valid nonblocking statistics',full]
                    else:
                        value=summary(reply)
                    row['summary']=value
                    actual.append(value);labels.append(label)
                after=stored(db);assert after==before
                connection.drop_database(db.name)
        finally:
            observe(captures,expected is None)
        compare(actual,expected,labels);expected=actual
    return len(actual)
