from itertools import product
from bson import BSON
from bulk_write_cases import raw_command

def capture(address,client):
    observations=[]
    with client(address) as connection:
        db=connection.lookup_missing_foreign
        for mode,action,size in product(['basic','basic_disk_false','prefix_classic','pipeline_empty','pipeline_uncorrelated'],['create','create_indexed','none'],[0,1]):
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id':i,'key':1} for i in range(4)])
            spec={'from':'foreign','as':'joined'}
            if mode!='pipeline_uncorrelated':spec.update(localField='key',foreignField='key')
            if mode.startswith('pipeline_'):spec['pipeline']=[]
            prefix=[{'$set':{'classic':True}}] if mode=='prefix_classic' else []
            command={'aggregate':'rows','pipeline':[*prefix,{'$lookup':spec}],'cursor':{'batchSize':size}}
            if mode=='basic_disk_false':command['allowDiskUse']=False
            row={'case':[mode,action,size],'command':BSON.encode(command).hex(),'replies':[],'trace':[]};observations.append(row)
            current=command
            for step in range(12):
                reply=raw_command(address,db.name,current);row['replies'].append(reply.raw.hex());decoded=BSON(reply.raw).decode()
                if not decoded['ok']:
                    row['trace'].append(['error',decoded]);break
                cursor=decoded['cursor'];batch=cursor.get('firstBatch',cursor.get('nextBatch'))
                row['trace'].append([bool(cursor['id']),cursor['ns'],[BSON.encode(document).hex() for document in batch]])
                if step==0 and action!='none':
                    db.foreign.insert_one({'_id':10,'key':1})
                    if action=='create_indexed':db.foreign.create_index('key',name='join_key')
                if not cursor['id']:break
                current={'getMore':cursor['id'],'collection':'rows','batchSize':1}
            else:raise AssertionError(('cursor did not exhaust',row['case']))
        connection.drop_database(db.name)
    return observations


def observe(rows,reference):pass

def lookup_missing_foreign(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None)
        if expected is not None:
            differences=[row['case'] for row,wanted in zip(rows,expected,strict=True) if row['trace']!=wanted['trace']]
            assert not differences,(len(differences),differences[:20])
        expected=rows
    return len(expected)
