"""Three and four facet consumers resume across tee batches and disposal."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command

def capture(address, client, rows=None):
    if rows is None: rows=[]
    with client(address) as connection:
        db=connection.facet_rotation_probe
        connection.drop_database(db.name)
        documents=[{'_id':f'{i:04d}','pad':'x'*(256*1024),'a':1,'b':1,'c':1} for i in range(802)]
        for start in range(0,len(documents),20):db.samples.insert_many(documents[start:start+20])
        ids=[row['_id'] for row in db.samples.find({}, {'_id':1}).sort('$natural',1)]
        assert ids==[doc['_id'] for doc in documents]
        previous=None
        for bad,rotation,disposal,first in product([0,401,801],range(3),range(4),[0,101]):
            if previous is not None:db.samples.update_one({'_id':f'{previous:04d}'},{'$set':{'a':1,'b':1,'c':1}})
            db.samples.update_one({'_id':f'{bad:04d}'},{'$set':{'a':0,'b':-1,'c':-1}})
            previous=bad
            expressions=[('a',{'$divide':[1,'$a']}),('b',{'$sqrt':'$b'}),('c',{'$ln':'$c'})]
            branches=[(name,[{'$project':{'_id':0,'size':{'$strLenBytes':'$pad'},'v':expr}}]) for name,expr in expressions]
            branches=branches[rotation:]+branches[:rotation]
            if disposal:
                position,limit={1:(3,1),2:(0,401),3:(1,401)}[disposal]
                branches.insert(position,('early',[{'$limit':limit},{'$project':{'_id':0,'size':{'$strLenBytes':'$pad'}}}]))
            command={'aggregate':'samples','pipeline':[{'$facet':dict(branches)}],'cursor':{'batchSize':first}}
            case=[bad,rotation,disposal,first]
            row = {'case': case, 'requests': [], 'replies': [], 'trace': []}
            rows.append(row)
            cursor_id = None
            cursor_collection = None
            for _ in range(30):
                row['requests'].append(BSON.encode(command).hex())
                reply = raw_command(address, db.name, command)
                row['replies'].append(reply.raw.hex())
                body = BSON(reply.raw).decode()
                if not body['ok']:
                    if body['code'] == 43:
                        assert cursor_id is not None and body['errmsg'] == f'cursor id {cursor_id} not found'
                        body['errmsg'] = 'cursor id <CURSOR_ID> not found'
                    row['trace'].append(['error', body])
                    if cursor_id is None or body['code'] == 43:
                        break
                else:
                    cursor = body['cursor']
                    cursor_id = cursor['id']
                    assert cursor['ns'].startswith(db.name + '.')
                    cursor_collection = cursor['ns'][len(db.name) + 1:]
                    row['trace'].append([bool(cursor_id), cursor['ns'],
                                         [BSON.encode(d).hex() for d in cursor.get('firstBatch', cursor.get('nextBatch'))]])
                    if not cursor_id:
                        break
                command = {'getMore': cursor_id, 'collection': cursor_collection,
                           'batchSize': max(first, 1)}
            else:
                raise AssertionError(('cursor did not exhaust', row['case']))
        connection.drop_database(db.name)
    return rows

def normalized(rows):
    return [row['trace'] for row in rows]


def observe(rows, reference):
    pass


def facet_logarithm_rotation(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        observe(rows, expected is None)
        actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
