import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

const results=[];
for (const address of JSON.parse(process.argv[2])) {
    const client=new MongoClient(`mongodb://${address}`, {directConnection:true,retryWrites:false,
        serverApi:{version:ServerApiVersion.v1,strict:true}});
    await client.connect();
    const db=client.db('find_modify_node');
    try {
        const rows=db.collection('rows');
        await rows.insertMany([{_id:1,n:1,a:[1,2]}, {_id:2,n:5,a:[3]}]);
        const observed=[
            await rows.findOneAndUpdate({_id:1},{$inc:{n:1}}),
            await rows.findOneAndUpdate({_id:1},{$inc:{n:1}},{returnDocument:'after',projection:{_id:0,n:1}}),
            await rows.findOneAndReplace({_id:2},{value:'replaced'},{returnDocument:'after'}),
            await rows.findOneAndDelete({_id:2}),
            await rows.findOneAndDelete({_id:2}),
            await rows.findOneAndUpdate({_id:3},{$set:{n:9}},
                {upsert:true,returnDocument:'after',includeResultMetadata:true}),
            await rows.findOneAndUpdate({$expr:{$eq:['$_id','$$target']}},[{$set:{n:{$add:['$n','$$delta']}}}],
                {let:{target:1,delta:1},returnDocument:'after'}),
            await rows.findOneAndUpdate({},{$inc:{n:1}},{sort:{n:-1},returnDocument:'after'}),
        ];
        assert.equal(observed[0].n,1);
        assert.deepEqual(observed[1],{n:3});
        assert.equal(observed[4],null);
        assert.equal(observed[5].lastErrorObject.upserted,3);
        assert.equal(observed[7]._id,3);
        await rows.createIndex({n:1},{unique:true});
        await assert.rejects(rows.findOneAndUpdate({_id:1},{$set:{n:10}}),error=>error.code===11000);
        observed.push(await rows.find().sort({_id:1}).toArray());
        const counter=db.collection('counter');
        await counter.insertOne({_id:1,n:0});
        const images=await Promise.all(Array.from({length:16},()=>
            counter.findOneAndUpdate({_id:1},{$inc:{n:1}},{returnDocument:'after'})));
        const numbers=images.map(image=>image.n).sort((a,b)=>a-b);
        assert.deepEqual(numbers,Array.from({length:16},(_,index)=>index+1));
        assert.equal((await counter.findOne({_id:1})).n,16);
        observed.push(numbers);
        results.push(observed);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(results[0],results[1]);
console.log('Node find-and-modify images, upserts, projections and concurrent increments passed');
