import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_set_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([
            {_id: 0, a: [3, 1, 1], b: [1, 2], n: 1},
            {_id: 1, a: [], b: [3], n: 1},
        ]);
        const fields = {
            union: {$setUnion: ['$a', '$b']},
            intersection: {$setIntersection: ['$a', '$b']},
            difference: {$setDifference: ['$a', '$b']},
            equal: {$setEquals: ['$a', '$b']},
            subset: {$setIsSubset: ['$a', '$b']},
        };
        const projected = await rows.aggregate([{$sort: {_id: 1}}, {$project: fields}], {batchSize: 1}).toArray();
        assert.deepEqual(projected, [
            {_id: 0, union: [1, 2, 3], intersection: [1], difference: [3], equal: false, subset: false},
            {_id: 1, union: [3], intersection: [], difference: [], equal: false, subset: true},
        ]);
        const matching = await rows.find({$expr: fields.subset}, {projection: {_id: 1}}).toArray();
        assert.deepEqual(matching, [{_id: 1}]);
        const grouped = await rows.aggregate([{$sort: {_id: 1}}, {$group: {
            _id: null, union: {$first: fields.union}, intersection: {$first: fields.intersection},
            difference: {$first: fields.difference}, equal: {$first: fields.equal}, subset: {$first: fields.subset},
        }}]).toArray();
        for (const field of ['union', 'intersection', 'difference']) grouped[0][field].sort((a, b) => a - b);
        assert.deepEqual(grouped, [{...projected[0], _id: null}]);
        assert.equal((await rows.updateMany({}, [{$set: fields}])).modifiedCount, 2);
        const stored = await rows.find({}, {projection: {a: 0, b: 0, n: 0}}).sort({_id: 1}).toArray();
        assert.deepEqual(stored, projected);
        const bound = await rows.aggregate([{$limit: 1}, {$project: {_id: 0, r: '$$r'}}], {
            let: {x: [1, 2], r: {$setDifference: ['$$x', [2]]}},
        }).toArray();
        assert.deepEqual(bound, [{r: [1]}]);
        const boundFind = await rows.find({$expr: {$setIsSubset: ['$$x', '$a']}}, {
            let: {x: [1]}, projection: {_id: 0, r: {$setUnion: ['$$x', [4]]}}, batchSize: 1,
        }).toArray();
        assert.deepEqual(boundFind, [{r: [1, 4]}]);
        await assert.rejects(rows.find({$expr: {$setIsSubset: ['$_id', []]}}).toArray(), e => e.code === 17046);
        for (const operation of [
            query => rows.deleteOne(query), query => rows.deleteMany(query),
            query => rows.updateOne(query, {$set: {changed: true}}),
            query => rows.updateMany(query, {$set: {changed: true}}),
        ]) {
            await assert.rejects(operation({$expr: {$setIsSubset: ['$missing', [1]]}}), e =>
                e.code === 17046 && e.message === 'both operands of $setIsSubset must be arrays. First argument is of type: missing');
            await assert.rejects(operation({$expr: {$setEquals: ['$a', {$divide: ['$n', 0]}, [9]]}}), e =>
                e.code === 2 && e.message === "can't $divide by zero");
        }
        assert.equal(await rows.countDocuments(), 2);
        assert.equal(await rows.countDocuments({changed: {$exists: true}}), 0);
        await assert.rejects(rows.aggregate([{$project: {r: {$setIsSubset: ['$_id', []]}}}]).toArray(), e => e.code === 17310);
        await assert.rejects(rows.aggregate([{$group: {_id: null, r: {$first: {$setIsSubset: ['$_id', []]}}}}]).toArray(), e => e.code === 7158100);
        const skipped = await rows.aggregate([{$group: {_id: null,
            r: {$first: {$setDifference: [null, {$divide: ['$n', 0]}]}}},
        }]).toArray();
        assert.deepEqual(skipped, [{_id: null, r: null}]);
        observations.push([projected, matching, grouped, stored, bound, boundFind, skipped]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node array set operations passed');
