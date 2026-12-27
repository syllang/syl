'use strict'

const { constants } = require('node:fs')
const { open } = require('node:fs/promises')
const { parseReport } = require('./report')

// Decoding, parsing and rendering each need additional memory beyond the
// serialized file. Bound the initial allocation, even for a growing report.
const maxBytes = 64 * 1024 * 1024

async function readReportFile(path, token) {
  if (token.isCancellationRequested) return
  const file = await open(path, constants.O_RDONLY | constants.O_NONBLOCK)
  try {
    const before = await file.stat()
    if (token.isCancellationRequested) return
    if (!before.isFile()) throw new Error('Choose a regular JSON report file.')
    if (before.size > maxBytes) {
      throw new Error('The editor supports reports up to 64 MiB. Narrow the top, select fewer signals with --signal, or omit --changes.')
    }
    const bytes = Buffer.alloc(before.size)
    let offset = 0
    while (offset < bytes.length && !token.isCancellationRequested) {
      const length = Math.min(bytes.length - offset, 1024 * 1024)
      const { bytesRead } = await file.read(bytes, offset, length, offset)
      if (!bytesRead) break
      offset += bytesRead
    }
    if (token.isCancellationRequested) return
    const after = await file.stat()
    if (token.isCancellationRequested) return
    if (offset !== before.size || before.size !== after.size || before.mtimeMs !== after.mtimeMs) {
      throw new Error('The hardware report changed while being read. Open it again.')
    }
    let data
    try {
      data = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes))
    } catch {
      throw new Error('The selected file is not valid UTF-8 JSON.')
    }
    return parseReport(data)
  } finally {
    await file.close()
  }
}

module.exports = { readReportFile }
