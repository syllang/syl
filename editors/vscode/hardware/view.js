'use strict'

const vscode = require('vscode')
const { realpath } = require('node:fs/promises')
const { verifyContent } = require('./report')

async function sourceLocations(sources) {
  // Syl canonicalizes file paths. Match a dirty symlink buffer before opening
  // its canonical file, which may still contain the previous revision.
  const aliases = new Map()
  // A report may point to generated RTL open in any language mode.
  const imported = sources.some(source => source.sha256)
  const dirty = vscode.workspace.textDocuments.filter(doc => doc.isDirty &&
    (imported || doc.languageId === 'syl') && doc.uri.scheme === 'file' && !doc.uri.authority)
  await Promise.all(dirty.map(async doc => {
    const path = await realpath(doc.uri.fsPath).catch(() => undefined)
    if (path) aliases.set(path, aliases.has(path) ? null : doc.uri)
  }))
  return Promise.all(sources.map(source => sourceLocation(source, aliases)))
}

async function sourceLocation(source, aliases) {
  let uri = vscode.Uri.parse(source.uri, true)
  if (uri.scheme === 'file' && aliases.size) {
    // Output paths in a source map may themselves contain symlinks.
    const key = source.sha256 && !aliases.has(uri.fsPath)
      ? await realpath(uri.fsPath).catch(() => uri.fsPath)
      : uri.fsPath
    if (aliases.has(key)) {
      uri = aliases.get(key)
      if (!uri) throw new Error('Multiple edited buffers refer to the same source file.')
    }
  }
  if (!['file', 'untitled'].includes(uri.scheme) && !(uri.scheme === 'syl-std' && source.sha256)) {
    throw new Error('This source link does not refer to a local file or open buffer.')
  }
  const { start, end } = source.range
  return new vscode.Location(uri, new vscode.Range(start.line, start.character, end.line, end.character))
}

async function revealSource(source, current) {
  const [{ uri, range }] = await sourceLocations([source])
  if (!current()) return
  const open = vscode.workspace.textDocuments.find(doc => doc.uri.toString() === uri.toString())
  if (uri.scheme === 'untitled' && !open) throw new Error('This buffer has been closed.')
  const doc = open || await vscode.workspace.openTextDocument(uri)
  if (!current()) return
  if (source.sha256) verifyContent(doc.getText(), source)
  if (!doc.validateRange(range).isEqual(range)) throw new Error('The source location is stale. Refresh the hardware view.')
  await vscode.window.showTextDocument(doc, { selection: range, preview: true })
}

class HardwareView {
  constructor(context) {
    this.changed = new vscode.EventEmitter()
    this.onDidChangeTreeData = this.changed.event
    this.roots = []
    this.items = new WeakSet()
    this.tree = vscode.window.createTreeView('syl.hardware', { treeDataProvider: this, showCollapseAll: true })
    context.subscriptions.push(this.changed, this.tree)
  }

  getTreeItem(node) {
    const state = vscode.TreeItemCollapsibleState
    const item = new vscode.TreeItem(node.label, (typeof node.children === 'function' || node.children?.length)
      ? (node.expanded ? state.Expanded : state.Collapsed)
      : state.None)
    if (node.id) item.id = node.id
    item.description = node.description
    item.tooltip = node.tooltip
    item.iconPath = new vscode.ThemeIcon(node.icon)
    if (node.signal) item.contextValue = 'syl.signal'
    if (node.page) {
      item.command = { command: 'syl.hardware.page', title: node.label, arguments: [node] }
    }
    if (node.location) {
      item.command = { command: 'syl.hardware.open', title: 'Open source', arguments: [node] }
    }
    if (node.tick) {
      item.command = { command: 'syl.sampleTrace', title: 'Sample at tick', arguments: [node] }
      item.tooltip = 'Sample all signals at tick ' + node.tick
    }
    return item
  }

  getChildren(node) {
    if (node && !this.items.has(node)) return []
    if (typeof node?.children === 'function') node.children = node.children()
    const children = node ? node.children || [] : this.roots
    for (const child of children) this.items.add(child)
    return children
  }

  clear(message) {
    this.roots = []
    this.items = new WeakSet()
    this.tree.message = message
    this.changed.fire()
  }

  async show(description, roots, origin, emptyMessage) {
    this.origin = origin
    this.roots = roots
    this.items = new WeakSet()
    this.tree.description = description
    this.tree.message = roots.length ? origin.report?.warning : emptyMessage
    this.changed.fire()
    await Promise.all([
      vscode.commands.executeCommand('setContext', 'syl.traceHistory', !!origin.report?.history),
      vscode.commands.executeCommand('setContext', 'syl.mappedSources', !!origin.report?.mappings.length),
      vscode.commands.executeCommand('setContext', 'syl.hardwareVisible', true)
    ])
    if (this.origin === origin) await vscode.commands.executeCommand('syl.hardware.focus')
  }
}

module.exports = { HardwareView, revealSource, sourceLocations }
