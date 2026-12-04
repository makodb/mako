from itertools import product

def setup(db):
    payload='v'*(1024*1024)
    db.rows.insert_many([{'_id':i,'p':payload} for i in range(80)])
    db.foreign.insert_one({'_id':1,'p':payload})

def requests():
    shapes={
        'plain':[], 'sort':[{'$sort':{'_id':1}}], 'skip_zero':[{'$skip':0}],
        'limit':[{'$limit':1}],
        'include':[{'$project':{'_id':1,'keys':1}}],
        'computed_project':[{'$project':{'_id':1,'keys':1,'tag':{'$add':[1,2]}}}],
        'set':[{'$set':{'tag':1}}], 'replace_root':[{'$replaceWith':'$$ROOT'}],
        'match_keys':[{'$match':{'keys':{'$exists':True}}}],
        'match_id':[{'$match':{'_id':None}}],
        'unwind_missing':[{'$unwind':{'path':'$absent','preserveNullAndEmptyArrays':True}}],
        'set_before_group':[], 'include_before_group':[], 'computed_before_group':[],
        'unwind_joined':[], 'unwind_other_after':[], 'match_keys_after':[],
    }
    for (name,prefix),batch in product(shapes.items(),[0,1]):
        pipeline=[{'$match':{'_id':{'$lt':17}}}]
        if name=='set_before_group':pipeline += [{'$set':{'tag':1}}]
        if name=='include_before_group':pipeline += [{'$project':{'_id':1,'p':1}}]
        if name=='computed_before_group':pipeline += [{'$project':{'_id':1,'p':1,'tag':{'$add':[1,2]}}}]
        pipeline += [{'$group':{'_id':None,'keys':{'$push':'$p'}}}]+prefix
        pipeline += [{'$lookup':{'from':'foreign','localField':'keys','foreignField':'p','as':'hit'}}]
        if name=='unwind_joined':pipeline += [{'$unwind':'$hit'},{'$count':'n'}]
        else:
            if name=='unwind_other_after':pipeline += [{'$unwind':{'path':'$absent','preserveNullAndEmptyArrays':True}}]
            if name=='match_keys_after':pipeline += [{'$match':{'keys':{'$exists':True}}}]
            pipeline += [{'$project':{'_id':0,'n':{'$size':'$hit'}}}]
        yield [name,batch],{'aggregate':'rows','pipeline':pipeline,'cursor':{'batchSize':batch}}


from bson import BSON
from bulk_write_cases import raw_command

def capture(address,client):
    rows=[]
    with client(address) as connection:
        db=connection.lookup_local_key
        connection.drop_database(db.name);setup(db)
        for case,command in requests():
            row={'case':case,'command':BSON.encode(command).hex(),'replies':[],'trace':[]};rows.append(row);current=command
            for _ in range(8):
                reply=raw_command(address,db.name,current);row['replies'].append(reply.raw.hex());decoded=BSON(reply.raw).decode()
                if not decoded['ok']:
                    row['trace'].append(['error',decoded]);break
                cursor=decoded['cursor'];batch=cursor.get('firstBatch',cursor.get('nextBatch'))
                row['trace'].append([bool(cursor['id']),cursor['ns'],[BSON.encode(document).hex() for document in batch]])
                if not cursor['id']:break
                current={'getMore':cursor['id'],'collection':command['aggregate'],'batchSize':1}
            else:raise AssertionError(('cursor did not exhaust',case))
        assert db.rows.count_documents({})==80 and db.foreign.count_documents({})==1
        connection.drop_database(db.name)
    return rows

def observe(rows,reference):pass

def lookup_local_key_plans(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None)
        if expected is not None:
            differences=[row['case'] for row,wanted in zip(rows,expected,strict=True) if row['trace']!=wanted['trace']]
            assert not differences,(len(differences),differences[:20])
        expected=rows
    return len(expected)
