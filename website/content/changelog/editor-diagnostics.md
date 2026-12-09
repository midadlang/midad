---
title: "An editor can show the checker's diagnostics while you type"
description: "midad-lsp speaks LSP over stdio and publishes what midad check would say about the buffer you are editing."
date: 2026-12-09
pr: 122
---

`crates/midad-lsp` is a language server that speaks LSP over stdio. On `initialize` it
advertises full-document sync and UTF-16 positions; on `didOpen` and `didChange` it checks
the buffer the editor holds and publishes the same diagnostics `midad check` reports for
that file, with the code, the range, the severity, the message and `source: "midad"`; on
`didClose` it publishes an empty list so nothing stays on screen. It calls the checker as a
library, the same three functions the command calls, so the two cannot disagree, and it
checks the unsaved buffer against the imports on disk rather than treating the buffer as a
file on its own. There is no completion, hover, code action or formatting yet, and the
checker's `fix` is not published.

What you can do now: `cargo install --path crates/midad-lsp`, then wire it into your editor
with the Neovim configuration in docs/EDITORS.md and see mistakes underlined as you type
instead of on the next `midad check`. `midad check` itself is unchanged.
