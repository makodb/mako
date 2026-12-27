"""Hashed raw BSON values and legacy byte representations."""
from itertools import product
import struct
from bson.datetime_ms import DatetimeMS
from bson import BSON
from bson.codec_options import CodecOptions,DatetimeConversion
from bson.raw_bson import RawBSONDocument
from bulk_write_cases import raw_command
CODEC=CodecOptions(datetime_conversion=DatetimeConversion.DATETIME_AUTO,unicode_decode_error_handler='surrogateescape')
RAW_CODEC=CodecOptions(document_class=RawBSONDocument,unicode_decode_error_handler='surrogateescape')

def raw_field(name,kind,data):
    if kind in [2,13,14]:payload=struct.pack('<i',len(data)+1)+data+b'\0'
    elif kind==6:payload=b''
    elif kind in [5,11,12,15]:payload=data
    else:raise AssertionError(kind)
    elements=bytes([kind])+name.encode()+b'\0'+payload
    return RawBSONDocument(struct.pack('<i',len(elements)+5)+elements+b'\0',RAW_CODEC)

def values():
    values=[(kind,data) for kind,data in product([2,13,14],[b'',b'abc',b'a\0b',b'\xff',b'\xc0\x80',b'\xed\xa0\x80',b'\xf4\x90\x80\x80'])]
    values.append((6,b''))
    for data in [b'',b'abc',b'\x00\xff']:
        values.append((5,struct.pack('<i',len(data))+b'\x00'+data))
        values.append((5,struct.pack('<i',len(data)+4)+b'\x02'+struct.pack('<i',len(data))+data))
    for pattern,flags in product([b'',b'a',b'\xff'],[b'',b'im']):values.append((11,pattern+b'\0'+flags+b'\0'))
    for namespace in [b'',b'abc',b'a\0b',b'\xff']:
        values.append((12,struct.pack('<i',len(namespace)+1)+namespace+b'\0'+bytes(range(12))))
    for code,scope in product([b'',b'return x',b'return\0x',b'\xff'],[{'x':1},{'x':1.5},{'x':{'a':1,'b':2}}]):
        data=struct.pack('<i',len(code)+1)+code+b'\0'+BSON.encode(scope)
        values.append((15,struct.pack('<i',len(data)+4)+data))
    return values

def capture(address,client,rows=None):
    if rows is None:rows=[]
    operands=values()
    with client(address) as connection:
        db=connection.hashed_index_raw_probe;connection.drop_database(db.name)
        for index,shape,binding,mode,first in product(range(len(operands)),range(4),['field','literal'],['field','group','group_key','facet'],[0,101]):
            kind,data=operands[index];db.samples.delete_many({})
            inserted=raw_command(address,db.name,{'insert':'samples','documents':[raw_field('v',kind,data)]})
            assert BSON(inserted.raw).decode(CODEC)['ok']
            operand='$v' if binding=='field' else raw_field('$literal',kind,data)
            operand=[operand,[operand],{'a':operand},{'z':1,'a':operand}][shape]
            expression={'$toHashedIndexKey':operand}
            pipeline=[{'$project':{'_id':0,'r':expression}}]
            if mode=='group':pipeline=[{'$group':{'_id':None,'r':{'$first':expression}}},{'$project':{'_id':0,'r':1}}]
            elif mode=='group_key':pipeline=[{'$group':{'_id':expression}},{'$project':{'_id':0,'r':'$_id'}}]
            elif mode=='facet':pipeline=[{'$facet':{'result':pipeline}}]
            command={'aggregate':'samples','pipeline':pipeline,'cursor':{'batchSize':first}}
            case=[index,shape,binding,mode,first];row={'case':case,'requests':[],'replies':[],'trace':[]};rows.append(row)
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

def hashed_index_raw(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
