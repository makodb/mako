"""Lookup filter movement across nested fields, predicates, caches and guards."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command

def predicates(path):
    field=lambda suffix:path+'.'+suffix
    return {
        'eq':{field('_id'):2},
        'ne':{field('_id'):{'$ne':0}},
        'gt':{field('_id'):{'$gt':0}},
        'in':{field('_id'):{'$in':[1,2]}},
        'nin':{field('_id'):{'$nin':[0,3]}},
        'not':{field('_id'):{'$not':{'$lte':0}}},
        'nor':{'$nor':[{field('_id'):0},{field('_id'):3}]},
        'or':{'$or':[{field('_id'):1},{field('_id'):2}]},
        'and':{'$and':[{field('_id'):{'$gt':0}},{field('den'):1}]},
        'mixed_and':{'_id':0,field('_id'):2},
        'mixed_or':{'$or':[{'_id':0},{field('_id'):2}]},
        'mixed_nor':{'$nor':[{'_id':0},{field('_id'):0}]},
        'exists':{field('safe'):{'$exists':True}},
        'type':{field('safe'):{'$type':'string'}},
        'size':{field('a'):{'$size':2}},
        'numeric':{field('a.0'):2},
        'elem_object':{field('objects'):{'$elemMatch':{'n':2}}},
        'elem_value':{field('a'):{'$elemMatch':{'$gt':0}}},
        'whole':{path:{'$type':'object'}},
        'whole_not':{path:{'$ne':None}},
        'expr':{'$expr':{'$eq':['$'+field('_id'),2]}},
        'expr_and':{'$expr':{'$eq':['$'+field('_id'),2]},field('den'):1},
        'always_false':{'$alwaysFalse':1},
        'empty_in':{field('_id'):{'$in':[]}},
        'empty_and':{'$and':[{field('_id'):2},{}]},
        'sequential':[{field('den'):1},{field('_id'):2}],
    }

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.lookup_match_guards
        connection.drop_database(db.name)
        db.rows.insert_many([{'_id':0,'key':1,'minimum':0,'nest':{'kept':0}},
                             {'_id':1,'key':1,'minimum':1,'nest':[{'kept':1},None]}])
        sources={}
        for bad in [None,0]:
            documents=[{'_id':i,'key':1,'den':0 if i==bad else 1,
                        'a':[i,i+1] if i else [],'objects':[{'n':i}],
                        **({'safe':'yes'} if i else {})} for i in range(4)]
            sources[bad]=documents;db['f'+str(bad)].insert_many(documents)
        for bad,path,mode,source,kind,first in product([None,0],['joined','nest.joined'],
                ['plain','index','preserve'],['keyed','correlated','documents'],predicates('joined'),[0,101]):
            pipeline=[{'$set':{'value':{'$divide':[1,'$den']}}}]
            spec={'from':'f'+str(bad),'as':path,'pipeline':pipeline}
            if source=='keyed':spec.update(localField='key',foreignField='key')
            elif source=='correlated':
                spec['let']={'minimum':'$minimum'}
                pipeline.append({'$match':{'$expr':{'$gte':['$_id','$$minimum']}}})
            else:
                del spec['from'];pipeline.insert(0,{'$documents':sources[bad]})
            unwind={'path':'$'+path}
            if mode=='index':unwind['includeArrayIndex']='position'
            if mode=='preserve':unwind['preserveNullAndEmptyArrays']=True
            predicate=predicates(path)[kind]
            filters=predicate if isinstance(predicate,list) else [predicate]
            command={'aggregate':'rows','pipeline':[{'$lookup':spec},{'$unwind':unwind}]+[
                {'$match':query} for query in filters], 'cursor':{'batchSize':first}}
            row={'case':[bad,path,mode,source,kind,first],'requests':[],'replies':[],'trace':[]}
            rows.append(row);cursor_id=None
            for step in range(15):
                row['requests'].append(BSON.encode(command).hex())
                reply=raw_command(address,db.name,command);row['replies'].append(reply.raw.hex())
                body=BSON(reply.raw).decode()
                if not body['ok']:
                    if body['code']==43:
                        assert cursor_id is not None and body['errmsg']==f'cursor id {cursor_id} not found'
                        body['errmsg']='cursor id <CURSOR_ID> not found'
                    row['trace'].append(['error',body])
                    if cursor_id is None or body['code']==43:break
                else:
                    cursor=body['cursor'];cursor_id=cursor['id']
                    documents=cursor.get('firstBatch',cursor.get('nextBatch'))
                    row['trace'].append([bool(cursor_id),[BSON.encode(document).hex() for document in documents]])
                    if not cursor_id:break
                command={'getMore':cursor_id,'collection':'rows','batchSize':max(first,1)}
            else:raise AssertionError(('cursor did not exhaust',row['case']))
        connection.drop_database(db.name)
    return rows

def normalized(rows):return [row['trace'] for row in rows]
def observe(rows,reference):pass

def lookup_match_guards(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);traces=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,trace,wanted in zip(rows,traces,expected,strict=True) if trace!=wanted]
            assert not differences,(len(differences),differences[:20])
        expected=traces
    return len(expected)
