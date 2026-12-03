"""Arithmetic diagnostics and computed-field evaluation order in writes."""
from itertools import product
from datetime import datetime,timezone
from bson import BSON,ObjectId,Binary,Regex
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command,canonical

def observe(rows,reference):
    """Capture full BSON for independent verification."""

def bulk_multi_arithmetic(addresses,client):
    expected=None
    invalid=[None,True,'text',{'x':1},[1,2],datetime(2020,1,1,tzinfo=timezone.utc),ObjectId('012345678901234567890123'),Binary(b'abc'),Regex('x')]
    codec=CodecOptions(document_class=RawBSONDocument)
    for address in reversed(addresses):
        out=[];labels=[];actual=[]
        with client(address) as connection:
            def run(label,document,update):
                connection.drop_database('bulk_multi_arithmetic')
                rows=connection.bulk_multi_arithmetic.rows;rows.insert_one(document)
                command={'bulkWrite':1,'nsInfo':[{'ns':'bulk_multi_arithmetic.rows'}],'ops':[{'update':0,'filter':{},'updateMods':update,'multi':True}]}
                reply=raw_command(address,'admin',command)
                stored=[row.raw.hex() for row in rows.with_options(codec_options=codec).find()]
                out.append({'case':label,'command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'rows':stored})
                labels.append(label);actual.append([canonical(reply),stored])
            for operator,value_number,path,id_number in product(['$inc','$mul'],range(len(invalid)),['n','nested.n','a.0'],range(3)):
                value=invalid[value_number];identifier=[1,'string',{'x':1}][id_number]
                document={'_id':identifier}
                if path=='n':document['n']=value
                elif path=='nested.n':document['nested']={'n':value}
                else:document['a']=[value]
                run(['modifier',operator,value_number,path,id_number],document,{operator:{path:2}})
            for operator,value_number in product(['$add','$multiply'],range(len(invalid))):
                run(['expression',operator,value_number],{'_id':1,'n':invalid[value_number]},[{'$set':{'out':{operator:['$n',2]}}}])
            for stage,reverse_spec,reverse_doc,nested in product(['$set','$addFields','$project'],[False,True],[False,True],[False,True]):
                fields=[('a',{'$divide':[1,'$zero']}),('b',{'$add':['$bad',1]})]
                if reverse_spec:fields.reverse()
                current=[('a',1),('b',2)]
                if reverse_doc:current.reverse()
                document={'_id':1,'zero':0,'bad':[]}
                if nested:
                    document['obj']=dict(current);spec={'obj':dict(fields)}
                else:
                    document.update(current);spec=dict(fields)
                run(['order',stage,reverse_spec,reverse_doc,nested],document,[{stage:spec}])
            connection.drop_database('bulk_multi_arithmetic')
        observe(out,expected is None)
        compare(actual,expected,labels);expected=actual
    return len(actual)
