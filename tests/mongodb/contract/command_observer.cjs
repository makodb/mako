// MongoDB driver's public generic command API. All addresses and operations
// come from the validated loopback program, never from a public URI.
'use strict';
const { MongoClient, MongoError, MongoServerError, BSON, ReadPreference } = require('mongodb');
const { request: req, port } = JSON.parse(require('node:fs').readFileSync(0, 'utf8'));
const topology = req.replica ? `replicaSet=${req.replica}` :
  req.balanced ? 'loadBalanced=true' : req.sharded ? 'directConnection=false' : 'directConnection=true';
const client = new MongoClient(`mongodb://127.0.0.1:${port}/?${topology}`, {
  monitorCommands: true, serverSelectionTimeoutMS: 6000, socketTimeoutMS: 10000
});
const db = client.db(req.database);
const events = [], pool = [], checkouts = [], rows = [], ended = [], batches = [];
const out = { events, pool, checkouts, rows, ended, batches, result: 'ok' };
const original = BSON.serialize(req.command);
const encode = value => BSON.serialize(value).toString('hex');
const key = e => `${e.address}/${e.connectionId}/${e.serviceId}`;
const setup = new Set(['drop', 'create', 'insert']);
let last, sessionId, server, connection, active = true;
const checked = new Set();
for (const event of ['connectionReady', 'connectionCheckedOut', 'connectionCheckedIn']) {
  client.on(event, e => {
    if (!active) return;
    pool.push(event);
    if (event === 'connectionCheckedOut') checked.add(e.connectionId);
    if (event === 'connectionCheckedIn') checked.delete(e.connectionId);
  });
}
client.on('commandStarted', e => {
  if (!active) return;
  const c = e.command, name = e.commandName;
  const entry = { name, db: e.databaseName, command: c };
  events.push(entry);
  if (setup.has(name)) return;
  const sid = c.lsid && encode(c.lsid);
  if (!sessionId) sessionId = sid;
  if (!server) server = e.address;
  if (!connection) connection = key(e);
  entry.session = !!sid && sessionId === sid;
  entry.server = server === e.address;
  if (req.balanced) entry.pinned = connection === key(e) && !!e.serviceId && checked.has(e.connectionId);
  if (name === 'getMore') {
    entry.link = (BSON.Long.isLong(c.getMore) || Number.isInteger(c.getMore)) &&
      last !== '0' && last === String(c.getMore);
  }
  if (name === 'killCursors') {
    entry.link = Array.isArray(c.cursors) && c.cursors.length === 1 && last !== '0' && last === String(c.cursors[0]);
  }
});
client.on('commandSucceeded', e => {
  if (!active || !e.reply.cursor) return;
  const cursor = e.reply.cursor;
  last = String(cursor.id);
  const batch = cursor.firstBatch || cursor.nextBatch;
  batches.push({ namespace: cursor.ns, size: batch.length, exhausted: last === '0' });
});

function configure(cursor, options) {
  if (!options) return;
  if ('batchSize' in options) cursor.setBatchSize(options.batchSize);
  if ('maxTimeMS' in options) cursor.setMaxTimeMS(options.maxTimeMS);
  if ('comment' in options) cursor.setComment(options.comment);
}

async function main() {
  let cursor, session;
  try {
    if (req.capped) {
      await db.dropCollection(req.capped.name);
      const collection = await db.createCollection(req.capped.name, req.capped.options);
      await collection.insertMany(req.capped.documents);
    }
    const options = { ...req.options };
    if (req.preferenceObject) options.readPreference = new ReadPreference(options.readPreference);
    if (req.session) {
      session = client.startSession();
      options.session = session;
      sessionId = encode(session.id);
    }
    if (req.single) {
      out.ok = (await db.command(req.command, options)).ok;
      return;
    }
    cursor = db.runCursorCommand(req.command, options);
    configure(cursor, req.more);
    if (req.balanced) {
      out.available = await cursor.hasNext();
      checkouts.push(checked.size);
    }
    if (req.capped) {
      for (let i = 0; i < 3; ++i) rows.push(await cursor.tryNext());
      out.closedAfterEmpty = cursor.closed;
    } else if (!req.closeEarly) {
      for (;;) {
        const doc = await cursor.next();
        if (doc === null) break;
        if (rows.length >= 16) throw new RangeError('unexpected result cardinality');
        rows.push(doc);
        ended.push(cursor.session.hasEnded);
        if (rows.length === req.changeAfter) configure(cursor, req.update);
      }
      if (req.balanced) checkouts.push(checked.size);
    }
  } catch (err) {
    out.error = err.name;
    out.result = err instanceof MongoServerError ? 'server' : err instanceof MongoError ? 'client' : 'other';
    if (err.code != null) out.code = err.code;
  } finally {
    if (cursor) {
      await cursor.close();
      out.closed = cursor.closed;
      out.killed = cursor.killed;
      out.sessionEnded = cursor.session.hasEnded;
      if (req.balanced && req.closeEarly) checkouts.push(checked.size);
    }
    out.unchanged = original.equals(BSON.serialize(req.command));
    out.initialPair = events.slice(0, 2);
    active = false;
    if (session) await session.endSession();
    await client.close();
  }
}
main().then(() => process.stdout.write(JSON.stringify(out))).catch(err => {
  console.error(err.name);
  process.exitCode = 1;
});
