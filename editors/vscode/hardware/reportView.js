'use strict'

const vscode = require('vscode')
const { realpath } = require('node:fs/promises')
const { parseReport, mappedTargets, verifyContent } = require('./report')
const { inHistory } = require('./history')
const { revealSource } = require('./view')

function registerEmbeddedSources(view) {
  return vscode.workspace.registerTextDocumentContentProvider('syl-std', {
    provideTextDocumentContent(uri) {
      const content = view.origin?.report?.embedded.get(uri.path)
      if (content == null || uri.authority || uri.query || uri.fragment) {
        throw new Error('Open the hardware report that supplies this embedded Syl source.')
      }
      return content
    }
  })
}

function display(view, uri, report) {
  return view.show(report.description, report.roots, { uri, report }, 'The hardware report is empty.')
}

async function openReport(view, uri, token) {
  if (!uri) {
    const files = await vscode.window.showOpenDialog({
      title: 'Select a Syl RTL map or trace report',
      filters: { 'JSON report': ['json'] }, canSelectMany: false
    })
    if (!files?.length || token.isCancellationRequested) return
    uri = files[0]
  }
  if (uri.scheme !== 'file' || uri.authority) throw new Error('Select a local hardware report.')
  const content = await vscode.workspace.fs.readFile(uri)
  if (token.isCancellationRequested) return
  let data
  try {
    data = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(content))
  } catch {
    throw new Error('The selected file is not valid UTF-8 JSON.')
  }
  await display(view, uri, parseReport(data))
}

async function sampleTrace(view, node) {
  const origin = view.origin
  const report = origin?.report
  if (!report?.history || (node?.tick && !view.items.has(node))) return
  const { start, end } = report.history
  const tick = node?.tick ?? await vscode.window.showInputBox({
    title: 'Sample all signals at a tick', value: report.time,
    prompt: 'Available ticks ' + start + ' through ' + end,
    validateInput: value => inHistory(value, report.history) ? undefined : 'Enter a tick within the recorded range.'
  })
  if (tick && view.origin === origin) await display(view, origin.uri, report.sample(tick))
}

async function followMapping(view) {
  const origin = view.origin
  const editor = vscode.window.activeTextEditor
  if (!origin?.report || !['file', 'syl-std'].includes(editor?.document.uri.scheme)) return
  const { document, selection } = editor
  const { version } = document
  const current = () => view.origin === origin && !document.isClosed && document.version === version &&
    vscode.window.activeTextEditor === editor && editor.selection.isEqual(selection)
  // A navigation command selects the whole half-open target range. Its
  // active end is just outside the symbol on an immediate return trip.
  const targets = uri => mappedTargets(origin.report.mappings, uri.toString(), selection.start)
  let choices = targets(document.uri)
  if (!choices.length && document.uri.scheme === 'file' && !document.uri.authority) {
    const path = await realpath(document.uri.fsPath).catch(() => undefined)
    if (!current()) return
    if (path && path !== document.uri.fsPath) choices = targets(vscode.Uri.file(path))
  }
  if (!choices.length) {
    vscode.window.showInformationMessage('No Syl and RTL pair covers this location in the loaded report.')
    return
  }
  const selected = choices.length === 1 ? choices[0] : await vscode.window.showQuickPick(choices, {
    title: 'Choose a mapped symbol', matchOnDescription: true
  })
  if (!selected || !current()) return
  verifyContent(document.getText(), selected.from)
  await revealSource(selected.to, current)
}

module.exports = { registerEmbeddedSources, openReport, sampleTrace, followMapping }
