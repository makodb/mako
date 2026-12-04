from itertools import product
from bson import BSON
from bulk_write_cases import raw_command

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.lookup_array_cap
        connection.drop_database(db.name);db.rows.insert_one({'_id':0,'key':1})
        sources=[]
        for kind,deltas,payload in [('array',[-1,0,1,899,900,901],1048530),('classic',[-1,0,1],1048427)]:
            for delta in deltas:
                foreign=[{'_id':i,'key':1,'payload':'x'*payload} for i in range(100)]
                foreign[-1]['payload']='x'*(payload+delta)
                sizes=[len(BSON.encode(row)) for row in foreign]
                assert sum(size+(9 if kind=='array' else 112) for size in sizes)==104857600+delta
                if kind=='classic':
                    foreign.append({'_id':100,'key':1});sizes.append(len(BSON.encode(foreign[-1])))
                name=kind+str(delta);db[name].insert_many(foreign);sources.append((kind,delta,name,sizes))
        for (kind,delta,name,sizes),mode,disk,batch in product(sources,['basic','pipeline'],[True,False],[0,1]):
            spec={'from':name,'localField':'key','foreignField':'key','as':'joined'}
            if mode=='pipeline':spec['pipeline']=[]
            command={'aggregate':'rows','pipeline':[{'$lookup':spec},{'$project':{'_id':0,'n':{'$size':'$joined'}}}],'allowDiskUse':disk,'cursor':{'batchSize':batch}}
            row={'case':[kind,delta,mode,disk,batch],'foreign_bson_sizes':sizes,'command':BSON.encode(command).hex(),'replies':[],'trace':[]};rows.append(row)
            for step in range(8):
                reply=raw_command(address,db.name,command);row['replies'].append(reply.raw.hex());body=BSON(reply.raw).decode()
                if not body['ok']:
                    row['trace'].append(['error',body]);break
                cursor=body['cursor'];documents=cursor.get('firstBatch',cursor.get('nextBatch'))
                row['trace'].append([bool(cursor['id']),[BSON.encode(document).hex() for document in documents]])
                if not cursor['id']:break
                command={'getMore':cursor['id'],'collection':'rows','batchSize':1}
            else:raise AssertionError(row['case'])
        connection.drop_database(db.name)
    return rows

def normalized(rows):return [row['trace'] for row in rows]
def observe(rows,reference):pass

def lookup_array_limits(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);traces=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,trace,wanted in zip(rows,traces,expected,strict=True) if trace!=wanted]
            assert not differences,(len(differences),differences[:20])
        expected=traces
    return len(expected)
