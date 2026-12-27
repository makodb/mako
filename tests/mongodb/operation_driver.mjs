import assert from 'node:assert/strict';
import {MongoClient, BSON} from 'mongodb';

const results=[];
for (const address of JSON.parse(process.argv[2])) {
    const client=new MongoClient(`mongodb://${address}`,{directConnection:true,retryWrites:false,appName:'operation-driver'});
    await client.connect();
    const session=client.startSession();
    const db=client.db('operation_driver');
    const admin=client.db('admin');
    const result=[];
    try {
        await db.dropDatabase();
        await db.collection('rows').insertMany(Array.from({length:100},(_,i)=>({_id:i,work:1000000})));
        const pipeline=[{$currentOp:{}},{$match:{'command.comment':'node-current-op'}},{$project:{_id:0,op:1,ns:1,lsid:1}}];
        const current=await admin.aggregate(pipeline,{session,comment:'node-current-op',batchSize:1}).toArray();
        assert.equal(current.length,1);
        assert.equal(current[0].op,'command');
        assert.equal(current[0].ns,'admin.$cmd.aggregate');
        assert.deepEqual(BSON.serialize({id:current[0].lsid.id}),BSON.serialize(session.id));
        result.push([current[0].op,current[0].ns]);
        const cursor=db.collection('rows').find({}, {session,comment:'node-idle-cursor',batchSize:1});
        assert.equal((await cursor.next())._id,0);
        const idle=await admin.aggregate([{$currentOp:{idleCursors:true}},{$match:{type:'idleCursor','cursor.originatingCommand.comment':'node-idle-cursor'}}],{session}).toArray();
        assert.equal(idle.length,1);
        assert.equal(idle[0].cursor.nDocsReturned,1);
        assert.equal(idle[0].cursor.nBatchesReturned,1);
        await cursor.close();
        const gone=await admin.aggregate([{$currentOp:{idleCursors:true}},{$match:{type:'idleCursor','cursor.originatingCommand.comment':'node-idle-cursor'}}],{session}).toArray();
        assert.deepEqual(gone,[]);
        const filter={$expr:{$eq:[{$reduce:{input:{$range:[0,'$work']},initialValue:0,in:{$add:['$$value',1]}}},-1]}};
        const pending=db.collection('rows').find(filter,{comment:'node-kill-op'}).toArray().then(rows=>({rows}),error=>({error}));
        let operation;
        const until=Date.now()+10000;
        while(Date.now()<until) {
            const reply=await admin.command({currentOp:1,'command.comment':'node-kill-op'});
            if(reply.inprog.length) {operation=reply.inprog[0];break;}
            await new Promise(resolve=>setTimeout(resolve,10));
        }
        assert.ok(operation);
        const killed=await admin.command({killOp:1,op:operation.opid});
        assert.equal(killed.info,'attempting to kill op');
        const {error}=await pending;
        assert.ok(error);
        assert.equal(error.code,11601);
        result.push(error.code);
        await assert.rejects(admin.command({aggregate:1,pipeline:[{$currentOp:{}}],cursor:{},apiVersion:'1',apiStrict:true},{session}),error=>error.code===323);
    } finally {
        await db.dropDatabase();
        await session.endSession();
        await client.close();
    }
    results.push(result);
}
assert.deepEqual(results[0],results[1]);
console.log('Node operation diagnostics passed');
