"""Raw date string bytes, legacy BSON tags and byte-preserving diagnostics."""
from itertools import product
import struct
from bson import BSON
from bson.codec_options import CodecOptions,DatetimeConversion
from bson.raw_bson import RawBSONDocument
from bulk_write_cases import raw_command
CODEC=CodecOptions(datetime_conversion=DatetimeConversion.DATETIME_AUTO,unicode_decode_error_handler='surrogateescape')
RAW_CODEC=CodecOptions(document_class=RawBSONDocument,unicode_decode_error_handler='surrogateescape')

def raw_field(name,kind,data):
    if kind in [2,14]:payload=struct.pack('<i',len(data)+1)+data+b'\0'
    elif kind==6:payload=b''
    else:raise AssertionError(kind)
    elements=bytes([kind])+name.encode()+b'\0'+payload
    return RawBSONDocument(struct.pack('<i',len(elements)+5)+elements+b'\0',RAW_CODEC)

def values():
    result=[(2,data) for data in [b'',b'2020-01-02',b'2020-01-02\0',b'2020-01-02\0x',b'2020\0-01-02',
        b'\xff',b'2020-01-02\xff',b'\xc0\x80',b'\xed\xa0\x80',b'\xf4\x90\x80\x80',b'\xe9',
        b'%Y-%m-%d',b'%Y-%m-%d\0',b'%Y-%m-%d\0%Q',b'%Y-%m-%d%\0',b'%Y-%m-%d%\xff',
        b'UTC',b'UTC\0',b'UTC\0x',b'America/New_York',b'America/New_York\xff']]
    result.extend([(6,b''),(14,b'2020-01-02'),(14,b'UTC'),(14,b'%Y-%m-%d'),(14,b'\xff')])
    return result

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.date_from_string_symbol_probe;connection.drop_database(db.name)
        for data,shape,operator,mode in product([b'x',b'long-symbol',b'\xff',b'x\0y'],range(6),range(3),range(8)):
            symbol=raw_field('v',14,data)
            document=symbol
            db.samples.delete_many({})
            assert BSON(raw_command(address,db.name,{'insert':'samples','documents':[document]}).raw).decode(CODEC)['ok']
            literal=raw_field('$literal',14,data)
            expression=['$v',literal,['$v'],{'value':'$v'}, {'$literal':symbol}, {'$literal':[symbol]}][shape]
            if operator==1:expression={'$dateFromString':{'dateString':'bad-date','onError':expression}}
            elif operator==2:expression={'$dateFromString':{'dateString':None,'onNull':expression}}
            if mode==0:pipeline=[{'$project':{'_id':0,'r':expression}}]
            elif mode==1:pipeline=[{'$project':{'_id':0,'r':{'$type':expression}}}]
            else:
                key=mode>=5
                pipeline=[{'$group':{'_id':expression}}] if key else [{'$group':{'_id':None,'r':{'$first':expression}}}]
                field='$_id' if key else '$r'
                if mode in [3,6]:pipeline.append({'$project':{'_id':0,'r':field}})
                elif mode in [4,7]:pipeline.append({'$project':{'_id':0,'r':{'$type':field}}})
            command={'aggregate':'samples','pipeline':pipeline,'cursor':{'batchSize':101}}
            reply=raw_command(address,db.name,command);body=BSON(reply.raw).decode(CODEC)
            if body['ok']:
                cursor=RawBSONDocument(reply.raw,RAW_CODEC)['cursor'];assert cursor['id']==0
                trace=['ok',[d.raw.hex() for d in cursor['firstBatch']]]
            else:trace=['error',body]
            rows.append({'case':[data.hex(),shape,operator,mode],'requests':[BSON.encode(command).hex()],'replies':[reply.raw.hex()],'trace':trace})
        connection.drop_database(db.name)
    return rows

def normalized(rows):return [row['trace'] for row in rows]
def observe(rows,reference):pass

def date_from_string_symbols(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
