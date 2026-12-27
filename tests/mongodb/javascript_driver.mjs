import assert from 'node:assert/strict';
import { BSON, MongoClient } from 'mongodb';

const results = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false, maxPoolSize: 1, socketTimeoutMS: 15000,
    });
    const db = client.db('javascript_node');
    const c = db.collection('rows');
    const call = (body, args = ['$x']) => ({$function: {body: new BSON.Code(body), args, lang: 'js'}});
    try {
        await db.dropDatabase();
        await c.insertMany([{_id: 1, x: 3}, {_id: 2, x: 4}, {_id: 3, x: 8}]);
        const ids = await c.find({$where: new BSON.Code('function() { return this.x % 2 === 0; }')})
            .sort({_id: 1}).batchSize(1).map(row => row._id).toArray();
        assert.deepEqual(ids, [2, 3]);
        const projected = await c.aggregate([{$project: {
            n: call('function(n){return n*n}'),
            long: call('function(n){return NumberLong(n)}'),
            oid: call('function(id){return id}', [new BSON.ObjectId('0123456789abcdef01234567')]),
        }}], {batchSize: 1, promoteValues: false}).toArray();
        for (const row of projected) {
            assert.equal(row.n._bsontype, 'Double');
            assert.equal(row.long._bsontype, 'Long');
            assert.equal(row.oid.toHexString(), '0123456789abcdef01234567');
        }
        // The reference can defer the aggregate deadline until the function
        // returns. Keep each call finite even when no interrupt is delivered.
        const bounded = 'function(){const end = Date.now()+400; while(Date.now()<end){} return true;}';
        for (const run of [
            () => c.find({$where: bounded}, {maxTimeMS: 100}).toArray(),
            () => c.aggregate([{$project: {v: call(bounded)}}], {maxTimeMS: 100}).toArray(),
        ]) {
            await assert.rejects(run, error => error.code === 50);
            assert.equal((await db.command({ping: 1})).ok, 1);
        }
        const update = [{$set: {n: call('function(n){return n+1}')}}];
        await assert.rejects(c.updateMany({$where: 'this.x > 3'}, update), error => error.code === 4649200);
        await c.updateMany({x: {$gt: 3}}, update);
        const seen = await c.find({n: {$exists: true}}).sort({_id: 1}).toArray();
        assert.deepEqual(seen.map(row => row.n), [5, 9]);
        const groups = await c.aggregate([
            {$group: {_id: {$mod: ['$x', 2]}, avg: {$accumulator: {
                init: new BSON.Code('function(){return {n:0,s:0}}'),
                accumulate: new BSON.Code('function(a,x){a.n++; a.s+=x; return a}'),
                accumulateArgs: ['$x'],
                merge: new BSON.Code('function(a,b){return {n:a.n+b.n,s:a.s+b.s}}'),
                finalize: new BSON.Code('function(a){return a.s/a.n}'),
                lang: 'js',
            }}}},
            {$sort: {_id: 1}},
        ], {batchSize: 1}).toArray();
        assert.deepEqual(groups, [{_id: 0, avg: 6}, {_id: 1, avg: 3}]);
        const reduce = {
            map: new BSON.Code('function(){emit(1,this.x*scale)}'),
            reduce: new BSON.Code('function(k,v){return Array.sum(v)}'),
            scope: {scale: 2},
        };
        const inline = await db.command({mapReduce: 'rows', ...reduce, out: {inline: 1}});
        assert.deepEqual(inline.results, [{_id: 1, value: 30}]);
        await db.command({mapReduce: 'rows', ...reduce, out: 'totals'});
        await db.command({mapreduce: 'rows', ...reduce, out: {reduce: 'totals'}, limit: 1, sort: {x: -1}});
        for (const out of [{inline: 1}, 'totals', {merge: 'totals'}, {reduce: 'totals'}]) {
            const explain = {mapReduce: 'rows', ...reduce, out};
            const report = await db.command({explain, verbosity: 'executionStats'});
            assert.equal(report.command.mapReduce, 'rows');
            assert.equal(report.stages[0].$cursor.executionStats.nReturned, 3);
            assert.equal(report.stages.find(stage => stage.$group).nReturned, 1);
            if (!out.inline) assert.equal(report.stages.at(-1).nReturned, 0);
        }
        const totals = await db.collection('totals').find().toArray();
        assert.deepEqual(totals, [{_id: 1, value: 46}]);
        results.push([ids, BSON.EJSON.stringify(projected, {relaxed: false}), seen, groups, inline, totals]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(results[0], results[1]);
