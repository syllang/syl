# syl_lsp

## Responsibilities

`syl_lsp` adapts Syl analysis services to the Language Server Protocol.

## Inputs

- LSP requests and notifications carried by `tower-lsp`
- `syl_session::AnalysisHost` snapshots
- protocol-neutral query results from `syl_query`
- source-coordinate data from `syl_span`

## Outputs

- LSP hover, definition, completion, and document-symbol responses
- published diagnostics with UTF-16 ranges derived from grouped query results
- the `syl/inspect` extension, advertised by `experimental.sylInspect`, with
  package-scoped hardware results and explicit top or instance choices
- the `syl_lsp` stdio server runner

## Allowed Dependencies

- `syl_query`
- `syl_session`
- `syl_span`
- `tokio`
- `tower-lsp`
- `serde` and `serde_json` (request and response types and dynamic watcher registration options)

## Forbidden Dependencies

- `syl_hir`
- `syl_sema`
- `syl_elab`
- `syl_hw`
- `syl_emit`
- `syl`
- `sylc`

## Allowed Responsibilities

- LSP protocol adaptation
- protocol-only `LspAdapter` mapping over session/query boundaries
- UTF-16 coordinate mapping
- diagnostic publishing, debounce, and stale-generation cancellation
- launching and serving the stdio language server

## Forbidden Responsibilities

- owning compiler semantic algorithms
- duplicating compiler workspace/session state outside `syl_session`
- defining protocol-neutral query DTOs
- generating hardware or backend text

## Public Surface Policy

Public items should exist only when an embedder or binary launcher must start or
host the server. Request handlers, mapping helpers, and debounce internals stay
private so the public surface remains a thin protocol adapter over
`syl_session` and `syl_query`.

For a custom transport, `SylLanguageServer::service(false)` returns the same
service and client socket as the stdio runner, including `syl/inspect`. Pass
`true` to disable implicit standard library discovery. A router built with
`LspService::new(SylLanguageServer::new)` supports standard LSP methods only.

Clients that see `experimental.sylInspectFocus` with method `syl/inspect` and
version 2 can send `focus: true` with a signal ID or position. The
`inspection` payload follows the [focused schema](../../api/inspect-v2.schema.json).
The default request and the top and instance choice flows retain v1 behavior.

If `experimental.sylInspectFocus.maxPageSize` is advertised, focused requests
may set `pageSize` from 1 through that limit. Read `page` on `chooseSignal`
or `inspection.page` on a signal result. Both contain `snapshot`, zero-based
`offset`, `total` and `next`. Continue with the same parameters and `cursor`
set to `next` until it is null. Clear the cursor before requesting a chosen
signal. Restart after a stale continuation (`-32801`). Malformed cursors and
unsupported limits return `-32602`.

Initialization discovers the nearest `syl.toml` above the primary workspace root,
including search roots and trusted opaque summaries. Without a manifest, every
workspace folder is a local import root. Run `syl_lsp --no-std` to disable
implicit standard library discovery. Explicit manifest roots remain available. File notifications reload manifests and
summary files, and refresh `.syl` roots after creates/deletes. Open editor overlays
survive reloads and take precedence over disk changes. Dynamic watchers are
registered when supported; clients may also send static file notifications.

Text synchronization advertises `INCREMENTAL` and applies every change in order
using the session's atomic UTF-16 edit API. Diagnostics use two cancellable lanes:
parse/HIR/TIR runs immediately on open/close or after a 150ms edit debounce, then
hardware DRC runs after a cooperative yield. Open/close requests defer DRC by
350ms to coalesce file batches. Edits use the same quiet period for both passes,
with the fast result always published first. Both execute on the
blocking pool over the same immutable snapshot. Navigation reuses that snapshot
without re-publishing session inputs or waiting on the host during background DRC.

Each workspace change cancels both diagnostic tokens before new snapshot work.
Generation and document-version checks reject stale results. The publisher merges
fast and DRC layers, clears obsolete diagnostics after edits, removals, or recovery
from manifest errors, and only republishes changed diagnostics or newly edited documents.

## Core Editor Capabilities

Document formatting shares the lossless formatter with `sylc fmt`. Completion
triggers on `.` and `:` and includes fields, views, variants and unconnected ports.
The server advertises references, prepare/rename, workspace symbols, inlay hints,
full semantic tokens, and signature help. The private editor adapter converts
query DTOs, groups rename edits by URI, and encodes UTF-16 semantic token deltas
against a fixed legend. Invalid renames return `InvalidParams`.

Editor handlers release the host lock after taking a snapshot and execute queries
on the blocking pool. A newer request in the same capability cancels its predecessor;
dropping a request also cancels its query token. Cancelled results are not returned
as successful responses. Signature help triggers on `(`, `,`, and `:`.

### Saved hardware instances

When `experimental.sylInspectInstance.version` is 1, pass a concrete
[instance v1](../../api/instance-v1.schema.json) object as `instance` in
`syl/inspect`. Omit `top` and `parameters`. Signal, position and focus options
remain available. The standalone source set in the editor must match the
saved design, including unsaved changes. A mismatch returns `-32801`.
Rebuild the instance before retrying. This mode accepts standalone designs
without memory images. Verify projects with manifests, locked dependencies
or resources through `sylc inspect --instance` in the trusted project.
