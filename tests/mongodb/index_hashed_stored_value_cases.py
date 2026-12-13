"""Stored hash keys from prepared-unique collisions, preserving raw BSON bytes."""
from itertools import product
import struct
from bson import BSON
from bson.raw_bson import RawBSONDocument
from bulk_write_cases import raw_command
from hashed_index_raw_cases import values as raw_values,raw_field,RAW_CODEC
from hashed_index_value_cases import input_values as ordinary_values
from hashed_index_numeric_cases import input_values as numeric_values

def operands():
    return [raw_field('k',kind,data).raw for kind,data in raw_values()]+[
        BSON.encode({'k':value}) for value in ordinary_values()+numeric_values()]

def renamed(raw,name):
    end=raw.index(b'\0',5)
    body=raw[4:5]+name.encode()+b'\0'+raw[end+1:-1]
    return struct.pack('<i',len(body)+5)+body+b'\0'

def shaped(raw,shape):
    if shape==0:return raw
    child=renamed(raw,'a' if shape==1 else '0')
    if shape==2:
        body=b'\x04a\0'+child
        child=struct.pack('<i',len(body)+5)+body+b'\0'
    body=b'\x03k\0'+child
    return struct.pack('<i',len(body)+5)+body+b'\0'

def document(raw,identifier):
    body=b'\x10_id\0'+struct.pack('<i',identifier)+raw[4:-1]
    return RawBSONDocument(struct.pack('<i',len(body)+5)+body+b'\0',RAW_CODEC)

def scenarios():return product(range(len(operands())),range(3))

def capture(address,client,rows=None):
    if rows is None:rows=[]
    inputs=operands()
    with client(address) as connection:
        db=connection.index_hashed_stored_value_probe
        for index,shape in scenarios():
            connection.drop_database(db.name)
            raw=shaped(inputs[index],shape)
            spec={'key':{'k':'hashed'},'name':'candidate','prepareUnique':True}
            commands=[{'createIndexes':'rows','indexes':[spec]},
                      {'insert':'rows','documents':[document(raw,1)]},
                      {'insert':'rows','documents':[document(raw,2)]},
                      {'find':'rows','projection':{'_id':1},'sort':{'_id':1}}]
            row={'case':[index,shape],'value':raw.hex(),'index':BSON.encode(spec).hex(),
                 'commands':[BSON.encode(command).hex() for command in commands],'trace':[]}
            rows.append(row)
            for command in commands:row['trace'].append(raw_command(address,db.name,command).raw.hex())
        connection.drop_database(db.name)
    return rows


def index_hashed_stored_value(addresses,client):
    from index_hashed_compare import compare
    return compare(addresses,client,capture,'stored-value')
