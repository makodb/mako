"""Hashed membership, collision buckets and stored keys across four starts."""
from itertools import product
from pathlib import Path
import socket
import subprocess
import tempfile
from bson import BSON
from bson.raw_bson import RawBSONDocument
from bulk_write_cases import canonical, raw_command


def observe(rows, reference):
    """Focused runners retain the complete raw command and result traces."""


def index_hashed_restart_suite(binary, mongod, results, client, process, wait_ready):
    layouts=list(product(range(4),range(3),['early','late']))
    patterns=[{'k':'hashed'},{'p':1,'k':'hashed'},{'k':'hashed','p':-1},{'k.x':'hashed'}]
    options=[{}, {'sparse':True}, {'partialFilterExpression':{'m':1}}]
    insertion=[4,1,7,2,9,5,0,11,3,8,6,10]
    expected=None
    for engine in ['reference','mako']:
        rows=[]
        with tempfile.TemporaryDirectory(prefix='mongodb-hashed-restart-') as directory:
            data=Path(directory)/'data';data.mkdir()
            for phase in range(4):
                with socket.socket() as reservation:
                    reservation.bind(('127.0.0.1',0));port=reservation.getsockname()[1]
                if engine=='reference':
                    args=[str(mongod),'--dbpath',str(data),'--bind_ip','127.0.0.1','--port',str(port),'--nounixsocket']
                else:
                    args=[str(binary),'--dbpath',str(data),'--bind',f'127.0.0.1:{port}']
                address=f'127.0.0.1:{port}'
                with (results/f'index-hashed-restart-{engine}-{phase}.log').open('w') as log:
                    with process(args,stdout=log,stderr=subprocess.STDOUT) as child:
                        wait_ready(address,child)
                        with client(address) as connection:
                            db=connection.index_hashed_restart_probe
                            for number,(ki,oi,timing) in enumerate(layouts):
                                name=f'rows_{number}';collection=db[name]
                                def document(identifier):
                                    value=[2.1,2.9,3.1,4.7][identifier%4]
                                    return {'_id':identifier,'k':{'x':value} if ki==3 else value,
                                            'p':identifier%2,'m':1,'v':identifier}
                                spec={'key':patterns[ki],'name':'candidate',**options[oi]}
                                commands=[]
                                if phase==0:
                                    if timing=='early':commands.append({'createIndexes':name,'indexes':[spec]})
                                    commands.append({'insert':name,'documents':[document(i) for i in insertion[:8]]})
                                if phase==1:
                                    commands.append({'insert':name,'documents':[document(i) for i in insertion[8:]]})
                                    if timing=='late':commands.append({'createIndexes':name,'indexes':[spec]})
                                field='k.x' if ki==3 else 'k'
                                if phase==2:
                                    commands.extend([
                                        {'delete':name,'deletes':[{'q':{'_id':7},'limit':1}]},
                                        {'insert':name,'documents':[document(7)]},
                                        {'update':name,'updates':[{'q':{'_id':2},'u':{'$set':{field:2.9}}},
                                                                  {'q':{'_id':9},'u':{'$set':{'m':0}}}]},
                                        {'insert':name,'documents':[{'_id':100,'k':{'x':[1]} if ki==3 else [1],'p':0,'m':1}]}])
                                hint='_id_' if phase==0 and timing=='late' else 'candidate'
                                commands.extend([
                                    {'find':name,'filter':{field:{'$in':[2.1,2.9]},'m':1},'hint':hint},
                                    {'find':name,'sort':{'_id':1}},
                                    {'listIndexes':name,'cursor':{}},
                                    {'count':name,'query':{field:2.9,'m':1},'hint':hint}])
                                trace=[raw_command(address,db.name,command).raw.hex() for command in commands]
                                rows.append({'case':[phase,ki,oi,timing],'commands':[BSON.encode(c).hex() for c in commands],'trace':trace})
        observe(rows,engine=='reference')
        actual=[[canonical(RawBSONDocument(bytes.fromhex(raw)))
                 for raw in row['trace']] for row in rows]
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(rows)
