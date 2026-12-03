import assert from 'node:assert/strict';
import {Decimal128, Long, MongoClient, ServerApiVersion} from 'mongodb';

const results=[];
for (const address of JSON.parse(process.argv[2])) {
    const client=new MongoClient(`mongodb://${address}`, {directConnection:true,retryWrites:false});
    await client.connect();
    const db=client.db('distinct_node');
    try {
        const rows=db.collection('rows');
        await rows.insertMany([{_id:1,a:[1,2,2],n:Long.fromNumber(1)},
            {_id:2,a:3,n:Decimal128.fromString('1')},{_id:3,a:[{b:4},{b:[5,6]}]}, {_id:4}]);
        const observed=[await rows.distinct('a',{_id:{$lt:3}}),await rows.distinct('a.b'),
            await db.collection('missing').distinct('a')];
        await rows.createIndex({a:1},{name:'candidate'});
        observed.push(await rows.distinct('a',{_id:{$lt:3}}, {hint:'candidate',maxTimeMS:10000}));
        const typed=await rows.distinct('n',{}, {promoteLongs:false});
        assert(typed[0] instanceof Long);
        assert.deepEqual(observed,[[1,2,3],[4,5,6],[],[1,2,3]]);
        results.push(observed);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
    const strict=new MongoClient(`mongodb://${address}`,{directConnection:true,retryWrites:false,
        serverApi:{version:ServerApiVersion.v1,strict:true}});
    try {
        await strict.connect();
        await assert.rejects(strict.db('distinct_node').collection('missing').distinct('a'),error=>error.code===323);
    } finally {await strict.close();}
}
assert.deepEqual(results[0],results[1]);
console.log('Node distinct and Stable API exclusion passed');
