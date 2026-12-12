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
    operands=values()
    with client(address) as connection:
        db=connection.date_from_string_raw_probe;connection.drop_database(db.name)
        for index,field,binding,mode,first,fallback in product(range(len(operands)),['dateString','format','timezone','onError','onNull'],['field','literal'],['field','group','group_key'],[0,101],[False,True]):
            kind,data=operands[index];db.samples.delete_many({})
            inserted=raw_command(address,db.name,{'insert':'samples','documents':[raw_field('v',kind,data)]})
            assert BSON(inserted.raw).decode(CODEC)['ok']
            operand='$v' if binding=='field' else raw_field('$literal',kind,data)
            args={'dateString':'2020-01-02',field:operand}
            if field=='onError':args['dateString']='bad-date'
            elif field=='onNull':args['dateString']=None
            if fallback:
                if field!='onError':args['onError']='conversion-failed'
                if field!='onNull':args['onNull']='null-input'
            expression={'$dateFromString':args}
            pipeline=[{'$project':{'_id':0,'r':expression}}]
            if mode=='group':pipeline=[{'$group':{'_id':None,'r':{'$first':expression}}},{'$project':{'_id':0,'r':1}}]
            elif mode=='group_key':pipeline=[{'$group':{'_id':expression}},{'$project':{'_id':0,'r':'$_id'}}]
            command={'aggregate':'samples','pipeline':pipeline,'cursor':{'batchSize':first}}
            case=[index,field,binding,mode,first,fallback];row={'case':case,'requests':[],'replies':[],'trace':[]};rows.append(row)
            cursor_id=None
            for _ in range(30):
                row['requests'].append(BSON.encode(command).hex());reply=raw_command(address,db.name,command)
                row['replies'].append(reply.raw.hex());body=BSON(reply.raw).decode(CODEC)
                if not body['ok']:
                    if body['code']==43:
                        assert cursor_id is not None and body['errmsg']==f'cursor id {cursor_id} not found'
                        body['errmsg']='cursor id <CURSOR_ID> not found'
                    row['trace'].append(['error',body])
                    if cursor_id is None or body['code']==43:break
                else:
                    cursor=RawBSONDocument(reply.raw,RAW_CODEC)['cursor'];cursor_id=cursor['id']
                    assert cursor['ns'].startswith(db.name+'.');collection=cursor['ns'][len(db.name)+1:]
                    row['trace'].append([bool(cursor_id),cursor['ns'],[d.raw.hex() for d in cursor.get('firstBatch',cursor.get('nextBatch'))]])
                    if not cursor_id:break
                command={'getMore':cursor_id,'collection':collection,'batchSize':max(first,1)}
            else:raise AssertionError(('cursor did not exhaust',case))
        connection.drop_database(db.name)
    return rows

def normalized(rows):return [row['trace'] for row in rows]
def observe(rows,reference):pass

def date_from_string_raw(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
