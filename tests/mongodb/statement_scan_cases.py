"""Indexed multi-writes: moving keys, multikey, competing plans and partial errors."""
from itertools import product
from bson import BSON
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command,canonical

def observe(rows,reference):
    """Artifact runners preserve full commands, replies and stored BSON."""

def statement_scans(addresses,client):
    expected=None
    for address in reversed(addresses):
        out=[];labels=[];actual=[];natural_actual=[];natural_expected=[];natural_labels=[]
        with client(address) as connection:
            codec=CodecOptions(document_class=RawBSONDocument)
            for layout,hint_number,query_number,action in product(
                ['scalar','descending','multikey','compound','two_indexes','sparse'],range(4),range(4),range(7)):
                connection.drop_database('statement_scans')
                rows=connection.statement_scans.rows
                documents=[]
                for i in [4,1,7,2,9,5,0,11,3,8,6,10]:
                    row={'_id':i,'n':i%4-1,'m':i%5,'mark':1,'hits':0}
                    if layout=='multikey':row['n']=[i%4-1,i%4+2]
                    if layout=='sparse' and i%3==0:del row['n']
                    documents.append(row)
                rows.insert_many(documents)
                key=[('n',-1)] if layout=='descending' else [('n',1),('m',-1)] if layout=='compound' else [('n',1)]
                options={'sparse':True} if layout=='sparse' else {}
                rows.create_index(key,name='n_idx',**options)
                if layout=='two_indexes':rows.create_index('m',name='m_idx')
                hints=[None,'n_idx','m_idx',{'$natural':-1}]
                queries=[{'n':{'$gte':0}}, {'$or':[{'n':{'$lt':0}},{'n':{'$gt':1}}]}, {'n':{'$gte':0},'m':{'$gte':0}}, {'_id':{'$gte':2,'$lt':9}}]
                updates=[{'$inc':{'n':2}},[{'$set':{'n':{'$add':['$n',1]}}}],{'$set':{'n':1}},{'$set':{'mark':1}},{'$inc':{'hits':1}},[{'$set':{'out':{'$divide':[1,{'$subtract':['$m',2]}]},'n':{'$add':['$n',1]}}}]]
                kind='delete' if action==6 else 'update'
                operation={'q':queries[query_number]}
                if action != 6: operation.update({'u':updates[action], 'multi':True})
                else: operation['limit']=0
                if hints[hint_number] is not None:operation['hint']=hints[hint_number]
                command={kind:'rows', 'deletes' if action == 6 else 'updates':[operation]}
                natural=list(rows.with_options(codec_options=codec).find().sort('$natural',-1)) if hint_number==3 else None
                reply=raw_command(address,'statement_scans',command)
                stored=[row.raw.hex() for row in rows.with_options(codec_options=codec).find().sort('_id',1)]
                label=[layout,hint_number,query_number,action]
                out.append({'case':label,'command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'rows':stored})
                labels.append(label)
                if natural is None:
                    actual.append([canonical(reply),stored])
                else:
                    # Natural order is engine-specific. Replay the observed
                    # order in MongoDB, then compare every reply/state byte.
                    with client(addresses[-1]) as oracle:
                        oracle.drop_database('statement_scans_oracle')
                        target=oracle.statement_scans_oracle.rows
                        target.insert_many([BSON(row.raw).decode() for row in reversed(natural)])
                        target.create_index(key,name='n_idx',**options)
                        if layout=='two_indexes':target.create_index('m',name='m_idx')
                        oracle_order=[row.raw.hex() for row in target.with_options(codec_options=codec).find().sort('$natural',-1)]
                        assert oracle_order==[row.raw.hex() for row in natural]
                        oracle_command=command
                        oracle_reply=raw_command(addresses[-1],'statement_scans_oracle',oracle_command)
                        oracle_stored=[row.raw.hex() for row in target.with_options(codec_options=codec).find().sort('_id',1)]
                        oracle.drop_database('statement_scans_oracle')
                    out[-1]['natural_order']=[row.raw.hex() for row in natural]
                    out[-1]['oracle']={'command':BSON.encode(oracle_command).hex(),'reply':oracle_reply.raw.hex(),'rows':oracle_stored,'order':oracle_order}
                    natural_actual.append([canonical(reply),stored])
                    natural_expected.append([canonical(oracle_reply),oracle_stored])
                    natural_labels.append(label)
                    actual.append('validated against MongoDB replay of observed natural order')
            connection.drop_database('statement_scans')
        observe(out,expected is None)
        failures=[]
        for values,wanted,names in [(natural_actual,natural_expected,natural_labels),(actual,expected,labels)]:
            try:compare(values,wanted,names)
            except AssertionError as error:failures.append(error)
        if failures:raise AssertionError(failures)
        expected=actual
    return len(actual)
