'use strict'

const { candidate, verify } = require('./compiler')
const { changed, checkedEdit, checkVersion, planDigest } = require('./guard')

// Keep the original and edited documents separate throughout review. The
// only mutating callback receives a fresh, version-checked single deletion.
async function review(session, ui) {
  const { root } = session
  const first = await checkedEdit(session)
  const report = await candidate(session)
  checkVersion(session)
  await ui.preview(first.text)
  checkVersion(session)
  const plan = await ui.choosePlan()
  if (!plan) return false
  const digest = await planDigest(root, plan)
  checkVersion(session)
  const proof = await verify(session, report, plan, digest)
  checkVersion(session)
  if (!await ui.confirm(proof)) return false

  // The prompt can remain open indefinitely. Recompute the entire candidate
  // and check plan bytes again, even if no file watcher event arrived.
  checkVersion(session)
  const apply = await ui.focusSource()
  await candidate(session)
  if (await planDigest(root, plan) !== digest) throw changed()
  const current = await checkedEdit(session)
  if (current.text !== first.text) throw changed()
  checkVersion(session)
  if (!await apply(current.start, current.end)) throw changed()
  return true
}

module.exports = { review }
