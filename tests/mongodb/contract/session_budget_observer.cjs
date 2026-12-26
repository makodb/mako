'use strict'

const { MongoClient, MongoInvalidArgumentError, MongoAPIError,
  MongoServerError, MongoOperationTimeoutError } = require('mongodb')
const { port, direct, request: req } = JSON.parse(require('node:fs').readFileSync(0, 'utf8'))

async function observe() {
  if (!direct || !Number.isInteger(port) || port <= 0 || port >= 65536) throw Error('private endpoint')
  const client = new MongoClient('mongodb://127.0.0.1:' + port, {
    monitorCommands: true, directConnection: true, serverSelectionTimeoutMS: 5000, ...req.client
  })
  const coll = client.db(req.database).collection(req.collection)
  const sample = { result: 'ok', events: [], maxTimeMS: [], session: true, transaction: true,
    inserted: false, callbacks: 0, ended: false }
  let session, watching = false, firstTxn, phase = 'start'
  try {
    await client.connect()
    await client.db('admin').command({ ping: 1 })
    session = client.startSession(req.session)
    client.on('commandStarted', e => {
      if (!watching) return
      const c = e.command
      const same = session.id?.id?.buffer != null && c.lsid?.id?.buffer != null &&
        Buffer.from(session.id.id.buffer).equals(Buffer.from(c.lsid.id.buffer))
      const setup = e.databaseName === req.database && c[e.commandName] === req.collection
      const finish = e.databaseName === 'admin' && ['commitTransaction', 'abortTransaction'].includes(e.commandName)
      const outside = phase === 'outside'
      let name = (setup || finish) ? e.commandName : 'other'
      if (outside && name === 'find') name = 'outside'
      sample.events.push(name)
      sample.maxTimeMS.push(Object.hasOwn(c, 'maxTimeMS') ? Number(c.maxTimeMS) : null)
      sample.session &&= c.lsid?.id != null && (outside ? !same : same)
      if (outside) {
        sample.transaction &&= c.txnNumber == null && c.autocommit == null && c.startTransaction == null
      } else {
        const first = sample.events.length === 1
        if (first) firstTxn = c.txnNumber?.toString()
        sample.transaction &&= firstTxn != null && c.txnNumber?.toString() === firstTxn &&
          c.autocommit === false && (first ? c.startTransaction === true : c.startTransaction == null)
      }
    })
    const insert = async opts => {
      phase = 'insert'
      const result = await coll.insertOne({ _id: 42, data: 'marker' }, { session, ...opts })
      sample.inserted = result.acknowledged === true && result.insertedId === 42
    }
    watching = true
    if (req.mode === 'callback' || req.mode === 'update') {
      await session.withTransaction(async current => {
        sample.callbacks++
        sample.session &&= current === session
        await insert({})
        const before = process.hrtime.bigint()
        await new Promise(resolve => setTimeout(resolve, req.pauseMS))
        sample.pausedUS = Number((process.hrtime.bigint() - before) / 1000n)
        phase = 'outside'
        sample.isolated = await coll.findOne({ _id: 42 }, { timeoutMS: req.outsideMS }) === null
        phase = 'read'
        if (req.mode === 'update') {
          const change = await coll.updateOne({ _id: 42, data: 'marker' }, { $set: { data: 'seen' } }, { session })
          sample.confirmed = change.matchedCount === 1 && change.modifiedCount === 1
        } else {
          const opts = Object.hasOwn(req, 'overrideMS') ? { timeoutMS: req.overrideMS } : {}
          const row = await coll.findOne({ _id: 42 }, { session, ...opts })
          sample.confirmed = row?._id === 42 && row.data === 'marker'
        }
        phase = 'finish'
      }, req.operation)
    } else {
      session.startTransaction()
      await insert({ timeoutMS: req.insertMS })
      phase = 'finish'
      if (req.mode === 'commit') await session.commitTransaction(req.operation)
      if (req.mode === 'abort') await session.abortTransaction(req.operation)
      if (req.mode === 'end') {
        await session.endSession(req.operation)
        sample.ended = session.hasEnded === true
      }
    }
  } catch (error) {
    if (error instanceof MongoOperationTimeoutError) sample.result = 'timeout'
    else if (error instanceof MongoServerError) sample.result = 'server'
    else if (phase === 'read' && (error instanceof MongoInvalidArgumentError || error instanceof MongoAPIError)
             && /timeout/i.test(error.message)) sample.result = 'validation'
    else sample.result = 'other'
  } finally {
    watching = false
    if (session) {
      if (!session.hasEnded) await session.endSession()
      if (req.mode !== 'end') sample.ended = session.hasEnded === true
    }
    await client.close()
  }
  return sample
}

observe().then(v => process.stdout.write(JSON.stringify(v)), () => { process.exitCode = 1 })
