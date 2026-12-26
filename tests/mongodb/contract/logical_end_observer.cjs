'use strict'

const { MongoClient, MongoExpiredSessionError } = require('mongodb')
const { port, direct, request: req } = JSON.parse(require('node:fs').readFileSync(0, 'utf8'))

async function classify(call) {
  try {
    await call()
    return 'accepted'
  } catch (error) {
    return error instanceof MongoExpiredSessionError ? 'ended' : 'other'
  }
}

async function observe() {
  if (!direct || !Number.isInteger(port) || port <= 0 || port >= 65536) throw Error('private endpoint')
  const client = new MongoClient('mongodb://127.0.0.1:' + port, {
    monitorCommands: true, directConnection: true, serverSelectionTimeoutMS: 5000
  })
  const sample = { events: [], errors: [], ended: [] }
  const ids = {}
  const state = req.state
  let phase
  const id = lsid => lsid?.id?.buffer == null ? null : Buffer.from(lsid.id.buffer).toString('hex')
  try {
    await client.connect()
    client.on('commandStarted', e => {
      if (!phase) return
      const ok = (e.databaseName === req.database && e.command[e.commandName] === req.collection) ||
        (e.databaseName === 'admin' && ['commitTransaction', 'abortTransaction'].includes(e.commandName))
      sample.events.push(phase + '.' + (ok ? e.commandName : 'other'))
      ids[phase] ??= []
      ids[phase].push(id(e.command.lsid))
    })
    client.on('commandFailed', e => { if (phase) sample.errors.push(e.failure.code) })
    const coll = client.db(req.database).collection(req.collection)
    const doc = { _id: 7 }
    const old = client.startSession()
    phase = 'before'
    sample.owner = old.client === client
    sample.before = !old.hasEnded
    if (state === 'read') sample.before &&= await coll.findOne(doc, { session: old }) === null
    const write = ['active', 'abort', 'commit', 'abort_error'].includes(state)
    if (write || state === 'starting') old.startTransaction()
    if (write) sample.before &&= (await coll.insertOne(doc, { session: old })).insertedId === 7
    if (state === 'commit') await old.commitTransaction()
    if (state === 'abort') await old.abortTransaction()
    phase = 'first'
    await old.endSession()
    sample.ended.push(old.hasEnded)
    const a = client.startSession()
    const b = client.startSession()
    const read = async session => {
      const row = await coll.findOne(doc, { session })
      return state === 'commit' ? row?._id === 7 && Object.keys(row).length === 1 : row === null
    }
    phase = 'a'
    const first = await read(a)
    for (phase of ['second', 'third']) {
      await old.endSession()
      sample.ended.push(old.hasEnded)
    }
    phase = 'expired'
    sample.read = await classify(() => coll.findOne(doc, { session: old }))
    sample.write = await classify(() => coll.insertOne({ _id: 8 }, { session: old }))
    phase = 'b'
    const second = await read(b)
    phase = 'again'
    const third = await read(a)
    sample.outside = first && second && third
    sample.distinct = id(a.id) !== id(b.id)
    const previous = [...(ids.before ?? []), ...(ids.first ?? [])]
    sample.identity = id(a.id) != null && id(b.id) != null && ids.a?.[0] === id(a.id) &&
      ids.again?.[0] === id(a.id) && ids.b?.[0] === id(b.id) &&
      previous.every(v => v != null && v === previous[0])
    phase = undefined
    await a.endSession()
    await b.endSession()
    return sample
  } finally {
    await client.close()
  }
}

observe().then(v => process.stdout.write(JSON.stringify(v)), () => { process.exitCode = 1 })
