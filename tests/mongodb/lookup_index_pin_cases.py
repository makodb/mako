"""Selected and unused foreign indexes across lookup cursor batches."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from lookup_foreign_pin_cases import normalized

def capture(address,client,rows=None):
    if rows is None:rows=[]
    configs=[('none',[]),('single', [('ascending',[('key',1)],{})]),('compound',[('compound',[('key',1),('other',1)],{})]),('short_last',[('compound',[('key',1),('other',1)],{}),('ascending',[('key',1)],{})]),('direction',[('ascending',[('key',1)],{}),('descending',[('key',-1)],{})]),('nonleading',[('nonleading',[('other',1),('key',1)],{})]),('sparse',[('sparse',[('key',1)],{'sparse':True})]),('hidden',[('hidden',[('key',1)],{'hidden':True})]),('compound_tie',[('key_other',[('key',1),('other',1)],{}),('key_aaa',[('key',1),('aaa',1)],{})])]
    with client(address) as connection:
        db=connection.lookup_index_pins
        for name,indexes in configs:
            for (dropped,_,_),allow,foreign,size in product(indexes,[True,False],['key','_id'],[0,1,6]):
                connection.drop_database(db.name)
                db.rows.insert_many([{'_id':i,'key':i%3} for i in range(6)])
                db.foreign.insert_many([{'_id':10+i,'key':i%3,'other':i} for i in range(6)])
                for index,keys,options in indexes:db.foreign.create_index(keys,name=index,**options)
                metadata=raw_command(address,db.name,{'listCollections':1,'filter':{'name':'foreign'},'cursor':{}})
                command={'aggregate':'rows','pipeline':[{'$lookup':{'from':'foreign','localField':'key','foreignField':foreign,'as':'joined'}}],'allowDiskUse':allow,'cursor':{'batchSize':size}}
                row={'case':[name,dropped,allow,foreign,size],'collection_metadata_reply':metadata.raw.hex(),'command':BSON.encode(command).hex(),'replies':[],'trace':[]};rows.append(row)
                current=command
                for step in range(16):
                    reply=raw_command(address,db.name,current);row['replies'].append(reply.raw.hex());decoded=BSON(reply.raw).decode()
                    if not decoded['ok']:
                        row['trace'].append(['error',decoded]);break
                    cursor=decoded['cursor'];batch=cursor.get('firstBatch',cursor.get('nextBatch'))
                    row['trace'].append([bool(cursor['id']),cursor['ns'],[BSON.encode(document).hex() for document in batch]])
                    if step==0:db.foreign.drop_index(dropped)
                    if not cursor['id']:break
                    current={'getMore':cursor['id'],'collection':'rows','batchSize':1}
                else:raise AssertionError(('cursor did not exhaust',row['case']))
        connection.drop_database(db.name)
    return rows

def observe(rows,reference):pass

def lookup_index_pins(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);traces=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,trace,wanted in zip(rows,traces,expected,strict=True) if trace!=wanted]
            assert not differences,(len(differences),differences[:20])
        expected=traces
    return len(expected)
