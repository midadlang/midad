# Editor support

A midad file is Markdown, so every editor already opens one. What no editor
knows is that the fenced blocks are a program.

`vscode/` holds a TextMate grammar (`syntaxes/midad.tmLanguage.json`), a
language configuration and the small `package.json` that makes VS Code load
them. The grammar is plain TextMate JSON, which is also what Sublime Text,
TextMate, Zed and anything built on `syntect` read, so it is the useful part if
you are wiring up another editor.

The grammar is colouring and nothing more: no diagnostics, no completion, no
hover. Live diagnostics come from the language server, `crates/midad-lsp`, which
is a separate program an editor starts over stdio; [docs/EDITORS.md](../docs/EDITORS.md)
has the Neovim configuration and the VS Code client, which this repository does
not ship yet. There is one checker behind both, so the editor and `midad check`
cannot disagree.

See `vscode/README.md` for installing it from this folder without publishing
anything.
