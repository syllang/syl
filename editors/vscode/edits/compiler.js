'use strict'

const { execFile } = require('node:child_process')
const fs = require('node:fs/promises')
const path = require('node:path')
const { isDeepStrictEqual } = require('node:util')

function compilerPath(server) {
  const executable = process.platform === 'win32' ? 'sylc.exe' : 'sylc'
  if (server === 'syl_lsp' || server === 'syl_lsp.exe') return executable
  if (!path.isAbsolute(server)) throw new Error('Set syl.lsp.path to the absolute path of syl_lsp.')
  return path.join(path.dirname(server), executable)
}

// Match the server's workspace discovery. With a manifest the compiler
// should decide which roots to load. A bare folder is an explicit input.
async function inputs(root) {
  for (let current = root; ; current = path.dirname(current)) {
    const manifest = path.join(current, 'syl.toml')
    try {
      await fs.access(manifest)
      return ['--manifest', manifest]
    } catch (error) {
      if (error.code !== 'ENOENT') throw error
    }
    if (path.dirname(current) === current) return ['.']
  }
}

function run(compiler, root, args, stdin, signal) {
  return new Promise((resolve, reject) => {
    const child = execFile(compiler, ['fix', '--json', '--diagnostics-format=json', ...args], {
      cwd: root, signal, windowsHide: true, timeout: 60000, maxBuffer: 2 * 1024 * 1024
    }, (error, stdout, stderr) => {
      if (error?.code === 'ENOENT') {
        return reject(new Error('Install sylc with the same toolchain as syl_lsp.'))
      }
      try {
        const report = JSON.parse(stderr)
        const issue = report.diagnostics.at(-1)
        if (issue) return reject(new Error(String(issue.code) + ' ' + issue.message))
        if (error || report.schema_version !== 1 || !Array.isArray(report.diagnostics)) {
          throw new Error()
        }
        resolve(JSON.parse(stdout))
      } catch {
        reject(new Error('Syl verification failed or timed out. Check that sylc matches syl_lsp.'))
      }
    })
    // If the process exits before reading stdin, its exit status and
    // diagnostic above determine the result. Never leave EPIPE unhandled.
    child.stdin?.on('error', error => {
      if (error.code !== 'EPIPE') reject(error)
    })
    child.stdin?.end(stdin)
  })
}

function requireMatch(report, edit, status) {
  // Disk files have version zero. The editor checks its own version at
  // each interaction, including immediately before the versioned edit.
  if (report?.schema_version !== 1 || report.status !== status ||
      !isDeepStrictEqual(report.candidate, { ...edit, document_version: 0 })) {
    throw new Error('The compiler and editor snapshots differ. Save the project and request a new preview.')
  }
}

async function candidate(session) {
  const { compiler, root, edit, signal } = session
  const report = await run(compiler, root, await inputs(root), undefined, signal)
  requireMatch(report, edit, 'candidate')
  if (report.verification !== null) throw new Error('Unexpected Syl candidate report.')
  return report
}

async function verify(session, preview, plan, digest) {
  const { compiler, root, edit, signal } = session
  const args = ['--verify', '-', '--plan', plan, ...await inputs(root)]
  const report = await run(compiler, root, args, JSON.stringify(preview), signal)
  requireMatch(report, edit, 'verified')
  const result = report.verification
  if (result?.status !== 'PASS' || result.replay !== 'pass' || result.plan_sha256 !== digest ||
      !Number.isSafeInteger(result.observations) || result.observations < 1 ||
      !Number.isSafeInteger(result.checks) || result.checks < result.observations) {
    throw new Error('The test plan did not verify the edited output.')
  }
  return result
}

module.exports = { candidate, compilerPath, verify }
