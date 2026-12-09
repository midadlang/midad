# midad for VS Code

Syntax highlighting for a midad program: the YAML frontmatter, the fence names
that make a Markdown file a program (`exec`, `fn`, `state`, `route:GET /path`,
`command:name`, `html:name`, `before`, `native:name`, `ai:intent`), the code
inside them, and ordinary Markdown prose outside them.

This is a grammar, not a language server. It colours what you type; it does not
diagnose it, and it does not start the server that does. Live diagnostics come
from `midad-lsp` in `crates/midad-lsp`; [docs/EDITORS.md](../../docs/EDITORS.md)
says what it does and how an editor is pointed at it.

## Install from this folder, without the marketplace

The extension is plain files: `package.json`, one TextMate grammar and a
language configuration. VS Code loads any folder placed in its extensions
directory.

```console
$ cp -r editors/vscode ~/.vscode/extensions/midad-0.0.1
```

Restart VS Code. Then open a `.midad.md` file, or set the language mode by hand
with **Change Language Mode → midad**.

Files ending in `.md` are left alone on purpose: registering `.md` would take
every README on the machine away from Markdown. Name a program `notes.midad.md`
and it is recognised; add this to `settings.json` if you would rather keep the
plain name:

```json
{ "files.associations": { "*.md": "midad" } }
```

## What is not here

- No diagnostics: `midad-lsp` publishes them, and this extension does not start
  it. No completion, hover or formatting either; `midad fmt` formats a file from
  the command line.
- No marketplace publication: that needs an account, and this repository does
  not create one.
