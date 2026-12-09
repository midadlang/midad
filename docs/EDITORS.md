# Editors: the language server

A midad file is Markdown, so every editor opens one, and the grammar in
[`editors/vscode`](../editors/vscode/README.md) colours the blocks that make it
a program. What no editor could do is tell you the program is wrong while you
type. `midad-lsp` does that now, and in this pass it does only that.

## What it is

`crates/midad-lsp` is a program that speaks the Language Server Protocol on
stdio. It is a new crate and nothing else changed: it calls the three functions
`midad check` calls (`project::load`, `project::analyze` and `project::lint` in
`midad-core`) and turns the result into LSP diagnostics. There is one checker,
so an editor and the command cannot disagree about a program.

The library, not the binary, because the answer is the same either way and the
library is the same three calls without starting a process on every keystroke or
needing a `midad` binary on `PATH`. What the command reports and the server does
not is the project-level diagnostics with no place in a program: `E0405` for a
vendored copy that does not match `midad.lock`, and `W003` for a copy nothing
records. A diagnostic with no range has nowhere to point in an editor.

## What it does

- On `initialize` it advertises full-document sync and `utf-16` positions, and
  nothing else: there is no completion, hover or code-action capability to
  advertise, because none of that is written.
- On `didOpen` and `didChange` it checks the buffer the editor holds and
  publishes the diagnostics for that file: the checker's code, range, severity
  (`1` is an error, `2` a warning) and message, with `source` set to `midad`.
- On `didClose` it publishes an empty list for that file, which is the only way
  a diagnostic stops being shown.
- The buffer is what gets checked, not the bytes on disk. The project is loaded
  from disk so that `imports:` resolve, and the entry file's bytes are then
  replaced with the buffer, so an unsaved edit is checked against the real
  import graph. Without that step every call into an imported module would be
  reported as an unknown name. A buffer that is not on disk yet is checked on
  its own, because it has no imports to resolve.
- Positions are UTF-16 code units, which is what the protocol means by
  `character`. The checker counts bytes, so on a line holding Arabic the two
  numbers differ, and the server publishes the protocol's.

## What it does not do

- No completion, hover, code actions or formatting. `midad fmt` formats a file.
- The checker's `fix` is not published. The diagnostic carries the message and
  the range; the shortest repair is still in `midad check` and `midad explain`.
- Only the file you are editing gets diagnostics. An error in an imported module
  appears when you open that module, or in `midad check` over the project.
- No incremental sync: every change sends the whole document. The checker reads
  the whole program anyway.
- Nothing is published to an editor marketplace, and this repository ships no
  VS Code client: the extension in `editors/vscode` is the grammar only.

## Install the server

```console
$ cargo install --path crates/midad-lsp
```

That puts `midad-lsp` in `~/.cargo/bin`. It takes no arguments: it reads LSP
messages on stdin and writes them on stdout, which is what an editor expects and
what makes it useless by hand.

## Neovim 0.10 or newer

```lua
vim.api.nvim_create_autocmd("FileType", {
  pattern = { "markdown", "midad" },
  callback = function(args)
    vim.lsp.start({
      name = "midad",
      cmd = { "midad-lsp" },
      root_dir = vim.fs.root(args.buf, { "midad.toml" })
        or vim.fs.dirname(vim.api.nvim_buf_get_name(args.buf)),
    })
  end,
})
```

A midad program is a Markdown file, so `FileType markdown` is the event that
matters. The second pattern covers a file you named `notes.midad.md` and set to
the `midad` language mode. `root_dir` is where the server looks for
`midad.toml`; a file in no project is rooted at its own directory.

## VS Code

VS Code starts no language server without an extension to start it, and this
repository does not ship that extension yet. The client is four files in a
folder of its own, and this is all of it:

`package.json`:

```json
{
  "name": "midad-lsp-client",
  "displayName": "midad language server",
  "version": "0.0.1",
  "publisher": "midadlang",
  "engines": { "vscode": "^1.100.0" },
  "main": "./extension.js",
  "activationEvents": ["onLanguage:midad"],
  "dependencies": { "vscode-languageclient": "^9.0.1" }
}
```

`extension.js`:

```js
const { LanguageClient, TransportKind } = require("vscode-languageclient/node");

let client;

function activate(context) {
  client = new LanguageClient(
    "midad",
    "midad",
    { command: "midad-lsp", transport: TransportKind.stdio },
    { documentSelector: [{ scheme: "file", language: "midad" }] }
  );
  context.subscriptions.push(client.start());
}

function deactivate() {
  return client ? client.stop() : undefined;
}

module.exports = { activate, deactivate };
```

Then, in that folder:

```console
$ npm install
$ npx @vscode/vsce package
$ code --install-extension midad-lsp-client-0.0.1.vsix
```

The client above follows the shape Microsoft's own sample client uses
(`LanguageClient(id, name, serverOptions, clientOptions)` and `TransportKind`);
it has not been run in VS Code from this repository, so treat the Neovim
configuration as the setup that is known to work and this one as the code that
should. `midad-lsp` has to be on the `PATH` VS Code sees.

## The grammar, which is separate

`editors/vscode` holds the TextMate grammar, its language configuration and the
`package.json` that loads them, and it keeps working without any of this: it is
syntax colouring, installed by copying the folder. The same grammar is what
Sublime Text, TextMate, Zed and anything built on `syntect` read.

## If it disagrees with the command

It should not, because it is the same three calls, and a test holds it there.
`crates/midad-lsp/tests/parity.rs` starts the server the way an editor does and
compares its list with `midad check --json` for every program the repository
ships: the 90 files under `eval/`, `examples/` and `lib/`. Code, severity, range
and message all have to match. A diagnostic the checker gains therefore reaches
the editor through the same pass that prints it, and one that reached a single
front door fails that test instead of waiting for someone to notice it in an
editor. The FFI declarations are in that test too: the sources the language's
own error tests use are written out as files and compared both ways, so a
`string` in an `extern "C"` signature is a refusal the editor shows, with the
same message the command prints.

The one difference the test allows for is the buffer: the editor's unsaved text
is what was checked, and the command reads the bytes on disk. Save the file and
run `midad check` on it; if the two still differ with the file saved, that is a
bug worth an issue with the file, the buffer and both answers.
