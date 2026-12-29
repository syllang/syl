'use strict'

const { createHash } = require('node:crypto')
const fs = require('node:fs/promises')
const path = require('node:path')
const { fileURLToPath } = require('node:url')

const digest = bytes => createHash('sha256').update(bytes).digest('hex')
const changed = () => new Error('The Syl project changed. Save your sources and request a new preview.')

async function readLocal(root, file, writable, limit) {
  const relative = path.relative(root, file)
  if (!relative || path.isAbsolute(relative) || relative === '..' || relative.startsWith('..' + path.sep) ||
      path.relative(file, await fs.realpath(file)) !== '' || relative.split(path.sep).includes('.syl')) {
    throw new Error('Choose a local workspace file outside the package cache, without symbolic links.')
  }
  const info = await fs.lstat(file)
  if (!info.isFile() || info.size > limit || info.nlink !== 1) {
    throw new Error('Choose an ordinary workspace file without links and within the size limit.')
  }
  if (writable) {
    if (!(info.mode & 0o222)) throw new Error('The source is read-only.')
    await fs.access(file, fs.constants.W_OK)
  }
  return fs.readFile(file)
}

async function planDigest(root, file) {
  return digest(await readLocal(root, file, false, 4 * 1024 * 1024))
}

function checkVersion(session) {
  const { document, edit, signal } = session
  if (signal.aborted || document.isClosed || document.isDirty ||
      !Number.isSafeInteger(edit.document_version) || edit.document_version <= 0 ||
      document.version !== edit.document_version) throw changed()
}

function matches(position, point) {
  return point?.line === position.line && point.character === position.character
}

async function checkedEdit(session) {
  checkVersion(session)
  const { edit, document, root } = session
  const file = document.uri.fsPath
  if (edit.schema_version !== 1 || edit.kind !== 'remove_duplicate_output_drive' ||
      edit.code !== 'E_MIDDLE_DUPLICATE_HARDWARE_DRIVER' || edit.new_text !== '' ||
      typeof edit.uri !== 'string' || path.relative(file, fileURLToPath(edit.uri)) !== '' ||
      typeof edit.expected_text !== 'string' || !edit.expected_text.endsWith('\n')) {
    throw new Error('Unsupported Syl edit.')
  }
  const source = document.getText()
  const bytes = Buffer.from(source, 'utf8')
  if (digest(bytes) !== edit.source_sha256 ||
      !bytes.equals(await readLocal(root, file, true, bytes.length))) throw changed()
  checkVersion(session)
  const { byte_start: first, byte_end: last, range } = edit.remove || {}
  const expected = Buffer.from(edit.expected_text, 'utf8')
  if (!Number.isSafeInteger(first) || !Number.isSafeInteger(last) ||
      first < expected.length || last > bytes.length || last - first !== expected.length ||
      !bytes.subarray(first, last).equals(expected) ||
      !bytes.subarray(first - expected.length, first).equals(expected)) throw changed()
  const prefix = bytes.subarray(0, first).toString('utf8')
  const suffix = bytes.subarray(last).toString('utf8')
  const text = prefix + suffix
  const start = document.positionAt(prefix.length)
  const end = document.positionAt(prefix.length + edit.expected_text.length)
  if (digest(text) !== edit.edited_sha256 || prefix + edit.expected_text + suffix !== source ||
      start.character !== 0 || end.character !== 0 || end.line !== start.line + 1 ||
      !matches(start, range?.start) || !matches(end, range?.end)) throw changed()
  return { text, start, end }
}

module.exports = { changed, checkedEdit, checkVersion, planDigest }
