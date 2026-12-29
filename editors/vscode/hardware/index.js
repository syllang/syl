'use strict'

const vscode = require('vscode')
const { inspect, updateLockErrors } = require('./request')
const { registerEmbeddedSources, openReport, sampleTrace, followMapping } = require('./reportView')
const { hardwareTree, allNavigationTargets } = require('./model')
const { stale } = require('./pages')
const { HardwareView, revealSource, sourceLocations } = require('./view')

const views = {
  hierarchy: 'Hierarchy',
  domains: 'Clock domains',
  cdc: 'Clock domain crossings',
  signal: 'Signal',
  paths: 'Paths and latency'
}

function fromEditor(mode) {
  const editor = vscode.window.activeTextEditor
  if (editor?.document.languageId !== 'syl' || !['file', 'untitled'].includes(editor.document.uri.scheme)) {
    throw new Error('Open a Syl source file or an untitled Syl buffer first.')
  }
  const cursor = ['drivers', 'consumers', 'signal', 'paths'].includes(mode)
  return { mode, document: editor.document, selection: cursor ? editor.selection : undefined }
}

function registerHardware(context, client, onWatchedInput) {
  const view = new HardwareView(context)
  context.subscriptions.push(registerEmbeddedSources(view))
  const lockErrors = new Set()
  const lockMessage = 'Resolve the Syl dependency lock error in Problems, then refresh the hardware view.'
  let pending
  let sendingInputs

  function register(id, action) {
    context.subscriptions.push(vscode.commands.registerCommand(id, async (...args) => {
      try {
        await action(...args)
      } catch (error) {
        if (error.code === -32800 || error instanceof vscode.CancellationError) return
        if (error.code === -32801) {
          vscode.window.showInformationMessage('Syl sources changed. Run the command again.')
          return
        }
        vscode.window.showErrorMessage('Syl hardware: ' + error.message)
      }
    }))
  }

  function invalidate() {
    if (pending?.kind === 'live') pending.cancel()
    if (view.origin?.document) {
      delete view.origin.pages
      const message = lockErrors.size ? lockMessage : 'Syl project inputs changed. Refresh to inspect the current design.'
      if (view.roots.length || view.tree.message !== message) view.clear(message)
    }
  }

  const watcher = vscode.workspace.createFileSystemWatcher('**/{*.syl,syl.toml,syl.lock}')
  context.subscriptions.push(
    watcher, watcher.onDidChange(invalidate), watcher.onDidCreate(invalidate), watcher.onDidDelete(invalidate),
    // Server registrations include IP and dependency files outside the folder.
    onWatchedInput(sent => {
      sendingInputs = sent
      invalidate()
    }),
    vscode.languages.onDidChangeDiagnostics(({ uris }) => {
      if (updateLockErrors(lockErrors, uris, client.diagnostics)) invalidate()
    }),
    vscode.workspace.onDidChangeTextDocument(event => {
      if (event.document.languageId === 'syl' && event.contentChanges.length) invalidate()
    }),
    vscode.workspace.onDidCloseTextDocument(doc => {
      if (view.origin?.overlays?.has(doc)) invalidate()
    }),
    vscode.workspace.onDidChangeConfiguration(event => {
      if (view.origin?.document && event.affectsConfiguration('syl.hardware.top')) view.origin.top = undefined
      if (event.affectsConfiguration('syl.hardware')) invalidate()
    }),
    { dispose: () => pending?.cancel() }
  )

  async function task(kind, action) {
    pending?.cancel()
    const active = new vscode.CancellationTokenSource()
    const operation = { kind, cancel: () => active.cancel() }
    pending = operation
    try {
      await action(active)
    } catch (error) {
      if (!active.token.isCancellationRequested) {
        if (kind === 'live' && error.code === -32801) invalidate()
        throw error
      }
    } finally {
      if (pending === operation) pending = undefined
      active.dispose()
    }
  }

  function run({ mode, document, selection, signal, top }, continuation) {
    if (lockErrors.size) throw new Error(lockMessage)
    // The active end of a forward selection lies outside a half-open symbol.
    const position = selection?.start
    return task('live', async active => {
      // The language client batches watched changes. Send those before the
      // next hardware request to avoid rebuilding the previous revision.
      if (sendingInputs) await sendingInputs
      if (active.token.isCancellationRequested) return
      if (document.isClosed) {
        if (continuation) throw stale()
        if (document.isUntitled) throw new Error('The source buffer is closed.')
        document = await vscode.workspace.openTextDocument(document.uri)
      }
      if (active.token.isCancellationRequested) return
      const config = vscode.workspace.getConfiguration('syl.hardware', document.uri)
      const params = {
        textDocument: client.code2ProtocolConverter.asVersionedTextDocumentIdentifier(document),
        position: position && client.code2ProtocolConverter.asPosition(position),
        signal, top: top || config.get('top')?.trim() || undefined,
        parameters: config.get('parameters'),
        maxDepth: config.get('maxDepth'), maxPaths: config.get('maxPaths')
      }
      const current = () => {
        const editor = vscode.window.activeTextEditor
        return !active.token.isCancellationRequested && !document.isClosed &&
          document.version === params.textDocument.version &&
          (!selection || (editor?.document === document && editor.selection.isEqual(selection)))
      }
      // Closing a clean preview while following a link preserves the snapshot.
      // Closing an unsaved overlay may replace it with different disk contents.
      const overlays = new Set(vscode.workspace.textDocuments.filter(
        doc => doc.languageId === 'syl' && (doc.isDirty || doc.isUntitled)
      ))
      if (!current()) return
      const data = await vscode.window.withProgress({
        location: vscode.ProgressLocation.Notification, title: 'Inspecting Syl hardware', cancellable: true
      }, async (_, progress) => {
        // Cancel a pending chooser too, so moving away cannot submit another
        // query for the previous cursor or a discarded unsaved dependency.
        if (progress.isCancellationRequested) active.cancel()
        const cancelIfStale = () => { if (!current()) active.cancel() }
        const subscriptions = vscode.Disposable.from(
          progress.onCancellationRequested(() => active.cancel()),
          vscode.window.onDidChangeTextEditorSelection(cancelIfStale),
          vscode.window.onDidChangeActiveTextEditor(cancelIfStale),
          vscode.workspace.onDidCloseTextDocument(closed => {
            if (closed === document || overlays.has(closed)) active.cancel()
          })
        )
        try {
          const load = page => current()
            ? inspect(client, params, vscode.window.showQuickPick, active.token, page)
            : undefined
          const result = await load(continuation)
          if (result && (mode === 'drivers' || mode === 'consumers')) {
            const targets = await allNavigationTargets(result, mode, load)
            if (!targets) return
            return { selected: result.selected, targets }
          }
          return result
        } finally {
          subscriptions.dispose()
        }
      })
      if (!current()) return
      if (data === null) {
        vscode.window.showInformationMessage('No signal at the cursor. Select a port, register, or wire.')
        return
      }
      if (!data) return
      if (mode === 'drivers' || mode === 'consumers') {
        const { targets } = data
        if (!targets.length) {
          vscode.window.showInformationMessage('No source locations for ' + mode + ' of ' + data.selected + '.')
        } else if (targets.length === 1) {
          await revealSource(targets[0], current)
        } else {
          const locations = await sourceLocations(targets)
          if (current()) {
            await vscode.commands.executeCommand('editor.action.goToLocations', document.uri, position, locations, 'peek')
          }
        }
        return
      }
      const origin = { mode, document, top: data.top, signal: data.selected || undefined, overlays, pages: data.pages }
      const empty = mode === 'cdc' ? 'No clock domain crossings reported.' : 'No items reported.'
      await view.show(views[mode] + ' · ' + data.top, hardwareTree(mode, data), origin, empty)
    })
  }

  const open = uri => task('report', active => openReport(view, uri, active.token))
  register('syl.openHardwareReport', open)
  register('syl.goToMappedSource', () => followMapping(view))
  register('syl.sampleTrace', node => sampleTrace(view, node))
  register('syl.goToDriver', () => run(fromEditor('drivers')))
  register('syl.findConsumers', () => run(fromEditor('consumers')))
  register('syl.showHierarchy', () => run(fromEditor('hierarchy')))
  register('syl.showClockDomains', () => run(fromEditor('domains')))
  register('syl.showCdc', () => run(fromEditor('cdc')))
  register('syl.showSignalPaths', () => run(fromEditor('paths')))
  register('syl.inspectSignal', node => {
    if (node?.signal) {
      if (view.items.has(node)) return run({ ...view.origin, mode: 'signal', signal: node.signal })
      return
    }
    return run(fromEditor('signal'))
  })
  register('syl.hardware.page', node => {
    const link = view.items.has(node) && view.origin?.pages?.[node.page]
    if (link) return run(view.origin, link)
  })
  register('syl.hardware.open', node => {
    if (view.items.has(node)) return revealSource(node.location, () => view.items.has(node))
  })
  register('syl.hardware.refresh', () => {
    if (view.origin?.report) return open(view.origin.uri)
    if (view.origin) return run(view.origin)
  })
  register('syl.hardware.close', async () => {
    pending?.cancel()
    view.origin = undefined
    view.clear()
    await vscode.commands.executeCommand('setContext', 'syl.hardwareVisible', false)
  })
}

module.exports = { registerHardware }
