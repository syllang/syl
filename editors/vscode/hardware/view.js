'use strict'

const vscode = require('vscode')
const { realpath } = require('node:fs/promises')

async function sourceLocations(sources) {
  // Syl canonicalizes file paths. Match a dirty symlink buffer before opening
  // its canonical file, which may still contain the previous revision.
  const aliases = new Map()
  const dirty = vscode.workspace.textDocuments.filter(doc => doc.isDirty &&
    doc.languageId === 'syl' && doc.uri.scheme === 'file' && !doc.uri.authority)
  await Promise.all(dirty.map(async doc => {
    const path = await realpath(doc.uri.fsPath).catch(() => undefined)
    if (path) aliases.set(path, aliases.has(path) ? null : doc.uri)
  }))
  return sources.map(source => sourceLocation(source, aliases))
}

function sourceLocation(source, aliases) {
  let uri = vscode.Uri.parse(source.uri, true)
  if (uri.scheme === 'file' && aliases.has(uri.fsPath)) {
    uri = aliases.get(uri.fsPath)
    if (!uri) throw new Error('Multiple edited buffers refer to the same source file.')
  }
  if (uri.scheme !== 'file' && uri.scheme !== 'untitled') {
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
    const item = new vscode.TreeItem(node.label, node.children?.length
      ? (node.expanded ? state.Expanded : state.Collapsed)
      : state.None)
    item.description = node.description
    item.tooltip = node.tooltip
    item.iconPath = new vscode.ThemeIcon(node.icon)
    if (node.signal) item.contextValue = 'syl.signal'
    if (node.location) {
      item.command = { command: 'syl.hardware.open', title: 'Open source', arguments: [node] }
    }
    return item
  }

  getChildren(node) {
    if (node && !this.items.has(node)) return []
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
    this.tree.message = roots.length ? undefined : emptyMessage
    this.changed.fire()
    await vscode.commands.executeCommand('setContext', 'syl.hardwareVisible', true)
    await vscode.commands.executeCommand('syl.hardware.focus')
  }
}

module.exports = { HardwareView, revealSource, sourceLocations }
