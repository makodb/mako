"""Count and distinct over view transformations, filters, bounds and hints."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command,canonical
from bson.raw_bson import RawBSONDocument

def pipelines():
    return [[],[{'$match':{'key':{'$gt':0}}}],
        [{'$project':{'_id':1,'key':1,'arr':'$items'}}],
        [{'$unwind':{'path':'$items','preserveNullAndEmptyArrays':True}}],
        [{'$skip':1},{'$limit':3}]]

def queries():
    return [{},{'key':1},{'key':{'$gte':0}},{'missing':None},
        {'$expr':{'$eq':['$key',1]}},{'_id':{'$in':[1,3,5]}},
        {'items.x':2},{'$or':[{'key':2},{'key':0}]}]

def scenarios():
    hints=[None,{'_id':1},'missing',{'$natural':-1}]
    limits=[{}, {'skip':1},{'limit':1},{'limit':-2},{'skip':2,'limit':2},
        {'skip':0,'limit':0},{'skip':-1},{'limit':1.5}]
    for pipeline,q,hint in product(range(5),range(8),range(4)):
        for option,values in enumerate(limits):
            command={'count':'v','query':queries()[q],**values}
            if hints[hint] is not None:command['hint']=hints[hint]
            yield [pipeline,'count',q,hint,option],command
        for key in ['key','items','items.x','items.0','arr.x','missing']:
            command={'distinct':'v','key':key,'query':queries()[q]}
            if hints[hint] is not None:command['hint']=hints[hint]
            yield [pipeline,'distinct',q,hint,key],command

def observe(rows,reference):
    pass

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.view_read_probe
        previous=None
        for case,command in scenarios():
            if case[0]!=previous:
                connection.drop_database(db.name)
                db.base.insert_many([{'_id':0,'key':0,'items':[{'x':1},{'x':2}]},
                    {'_id':1,'key':1,'items':[{'x':2},{'x':[1,2]}]},
                    {'_id':2,'key':1,'items':[]},{'_id':3,'key':2,'items':[7,None,{'x':3}]},
                    {'_id':4,'key':2},{'_id':5,'key':None,'items':{'x':4}}])
                request={'create':'v','viewOn':'base','pipeline':pipelines()[case[0]]}
                setup={'request':BSON.encode(request).hex(),'reply':raw_command(address,db.name,request).raw.hex()}
                previous=case[0]
            reply=raw_command(address,db.name,command)
            rows.append({'case':case,'setup':setup,'request':BSON.encode(command).hex(),'reply':reply.raw.hex()})
        connection.drop_database(db.name)
    return rows

def normalized(rows):
    return [{'setup':canonical(RawBSONDocument(bytes.fromhex(row['setup']['reply']))),
        'reply':distinct_reply(row['reply'])} for row in rows]

def view_reads(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)


def distinct_reply(raw):
    source=bytes.fromhex(raw);reply=RawBSONDocument(source)
    if reply.get('ok') and 'values' in reply:
        body={key:reply[key] for key in reply}
        assert BSON.encode(body)==source, 'normalizer must retain every BSON type and field'
        body['values']=sorted(body['values'],key=lambda value:BSON.encode({'v':value}))
        reply=RawBSONDocument(BSON.encode(body))
    return canonical(reply)
