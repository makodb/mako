from itertools import product

def setup(db):
    db.rows.insert_one({'_id': 0, 'key': 1})
    payload = 'x' * (1024 * 1024)
    for count in [17, 101]:
        db[f'f{count}'].insert_many([{'_id': i, 'key': 1, 'payload': payload} for i in range(count)])
    db.large.insert_many([{'_id': i, 'key': 1, 'payload': payload * 9} for i in range(2)])

def _requests():
    tails = {'output': [], 'size': [{'$project': {'_id': 0, 'n': {'$size': '$joined'}}}],
             'count': [{'$count': 'n'}], 'unwind_count': [{'$unwind': '$joined'}, {'$count': 'n'}]}
    for count, mode, tail, batch in product([17, 101], ['basic', 'pipeline'], tails, [0, 101]):
        spec = {'from': f'f{count}', 'localField': 'key', 'foreignField': 'key', 'as': 'joined'}
        if mode == 'pipeline': spec['pipeline'] = []
        yield [count, mode, tail, batch], {'aggregate': 'rows', 'pipeline': [{'$lookup': spec}, *tails[tail]], 'cursor': {'batchSize': batch}}
    for inner, batch in product(['large_document', 'large_group'], [0, 101]):
        pipeline = [{'$set': {'payload': {'$concat': ['$payload', '$payload']}}}] if inner == 'large_document' else [{'$group': {'_id': None, 'rows': {'$push': '$$ROOT'}}}]
        spec = {'from': 'large', 'pipeline': pipeline, 'as': 'joined'}
        yield [inner, batch], {'aggregate': 'rows', 'pipeline': [{'$lookup': spec}, *tails['size']], 'cursor': {'batchSize': batch}}


def requests():
    for case,command in _requests():
        # Only the four previously excluded coalescing cases belong here.
        if not (len(case)==4 and case[0]==101 and case[2]=='unwind_count'):continue
        yield case,command

def observe(rows,reference):pass

def capture(address,client,rows=None):
    from bson import BSON
    from bulk_write_cases import raw_command
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.lookup_resources;connection.drop_database(db.name);setup(db)
        for case,command in requests():
            row={'case':case,'requests':[],'replies':[],'trace':[]};rows.append(row);cursor_id=None
            for step in range(12):
                row['requests'].append(BSON.encode(command).hex())
                reply=raw_command(address,db.name,command);row['replies'].append(reply.raw.hex());body=BSON(reply.raw).decode()
                if not body['ok']:
                    if body['code']==43:
                        assert cursor_id is not None and body['errmsg']==f'cursor id {cursor_id} not found'
                        body['errmsg']='cursor id <CURSOR_ID> not found'
                    row['trace'].append(['error',body])
                    if cursor_id is None or body['code']==43:break
                else:
                    cursor=body['cursor'];cursor_id=cursor['id'];batch=cursor.get('firstBatch',cursor.get('nextBatch'))
                    row['trace'].append([bool(cursor_id),[BSON.encode(document).hex() for document in batch]])
                    if not cursor_id:break
                command={'getMore':cursor_id,'collection':'rows','batchSize':1}
            else:raise AssertionError(('cursor did not exhaust',case))
        assert sorted(db.list_collection_names())==['f101','f17','large','rows']
        assert db.rows.count_documents({})==1 and db.f101.count_documents({})==101
        connection.drop_database(db.name)
    return rows

def lookup_unwind_resources(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);traces=[row['trace'] for row in rows]
        if expected is not None:
            differences=[row['case'] for row,trace,wanted in zip(rows,traces,expected,strict=True) if trace!=wanted]
            assert not differences,(len(differences),differences[:20])
        expected=traces
    return len(expected)

def normalized(rows):return [row["trace"] for row in rows]
