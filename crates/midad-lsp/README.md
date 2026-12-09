# midad-lsp

The midad language server: a program that speaks the Language Server Protocol on
stdio and publishes the diagnostics `midad check` already computes.

It does one thing today. On `initialize` it advertises full-document sync, on
`didOpen` and `didChange` it checks the buffer the editor holds and publishes
diagnostics carrying the checker's code, range, severity and message, and on
`didClose` it clears them. No completion, no hover, no code actions, no
formatting.

```sh
cargo build -p midad-lsp
# then point an editor at target/debug/midad-lsp, or install it:
cargo install --path crates/midad-lsp
```

`docs/EDITORS.md` has the VS Code and Neovim setup, and says what the server
does not do.
