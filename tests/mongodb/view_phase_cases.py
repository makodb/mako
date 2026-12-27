"""View IDL error precedence and durable catalog creation before pipeline errors."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from view_creation_probe_v2 import normalized as normalize_replies

def scenarios():
    yield from product(range(5),range(8),[False,True])

def observe(rows,reference):
    pass

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.view_phase_probe
        pipelines=[[],[{}],[{'$unknown':1}],[{'$project':{'x':{'$unknown':1}}}],
            [{'$project':{'x':{'$divide':[1,0]}}}],[{'$out':'other'}],{},[1]]
        for source,pipeline,reverse in scenarios():
            connection.drop_database(db.name)
            command={'create':'v'}
            options={'pipeline':pipelines[pipeline]}
            if source!=4:options={'viewOn':['base','','$bad',None][source],**options}
            command.update(reversed(list(options.items())) if reverse else options)
            row={'case':[source,pipeline,reverse],'requests':[],'trace':[]};rows.append(row)
            for request in [command,{'listCollections':1,'cursor':{}},
                {'find':'system.views','filter':{},'sort':{'_id':1}}]:
                row['requests'].append(BSON.encode(request).hex())
                row['trace'].append(raw_command(address,db.name,request).raw.hex())
        connection.drop_database(db.name)
    return rows

def normalized(rows):
    ordered=[]
    for row in rows:
        trace=list(row['trace']);body=BSON(bytes.fromhex(trace[1])).decode()
        if body['ok']:body['cursor']['firstBatch'].sort(key=lambda entry:entry['name'])
        trace[1]=BSON.encode(body).hex();ordered.append({'trace':trace})
    return normalize_replies(ordered)

def view_phases(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
