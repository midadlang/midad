---
title: Build a small tool, step by step
description: Build one program in five steps. It reads a file and counts what is in it, takes a path from the command line, publishes the counts over HTTP, and calls that endpoint back.
---

# Build a small tool, step by step

This page builds one program, and it does not skip the middle. The program
starts as three lines that read a file and count its lines. It ends as a command
you can point at any file, plus a small server that publishes the same counts,
plus a call from the command back to that server.

Every midad block below was run while this page was built, and the output under
each one is what the program printed. Nothing here is a sketch: save a block to
a file and it runs.

The file the tool reports on:

````file notes.txt
midad runs a Markdown file as a program.
The prose around the code is documentation,
and the blocks are the code.
````

## Step 1: read the file and count its lines

A midad program is a Markdown file. The frontmatter is part of the program: it
names the language version, names the module, and asks for the permissions the
program needs. `read_file` is not allowed without a grant, so the program asks
for the one file it reads.

````midad run report.md
---
midad: "0.1"
module: report
permissions:
  fs_read: ["notes.txt"]
---

# notes report

```exec
let text = unwrap_or(read_file("notes.txt"), "");
let lines = split(trim(text), "\n");
print("lines: " + str(len(lines)));
```
````
```output
lines: 3
```

Three details in those nine lines.

`read_file` answers an option, not a string. A file that is not there is a value
(`None`) rather than a stopped program, so `unwrap_or(..., "")` supplies an empty
string and the count still prints. [Missing values and errors](../learn/06-missing-and-errors.md)
is the whole story.

`trim` drops the newline at the end of the file, which would otherwise split into
a fourth, empty line. Without it this program prints `lines: 4`.

`str` turns the number into a string, because `+` on a string and a number is not
addition you want.

## Step 2: count words too, in a function

The counting moves into a function, and the function returns a map. A map with
`lines` and `words` is also the shape the server publishes in step 5, so one
function serves both.

````midad run report.md
---
midad: "0.1"
module: report
permissions:
  fs_read: ["notes.txt"]
---

# notes report

```fn
function counts(text: string): map {
  let lines = split(trim(text), "\n");
  let words = 0;
  for line in lines {
    for word in split(line, " ") {
      if word != "" {
        words = words + 1;
      }
    }
  }
  return {"lines": len(lines), "words": words};
}
```

```exec
let text = unwrap_or(read_file("notes.txt"), "");
print(json.stringify(counts(text)));
```
````
```output
{"lines":3,"words":21}
```

`json.stringify` prints the map as one JSON object, which is easier to read in a
terminal and easier to pipe into something else than two separate lines.

The `if word != ""` is not decoration: splitting a line on a single space turns
two spaces in a row into an empty string, and an empty string is not a word.

## Step 3: take the path from the command line

A `command:` block runs when you name it after the file. The words after the
command name arrive in `args`, as a list of strings, so the tool stops being
about one hard-coded file.

The grant changes with it. Step 1 could name `notes.txt` because the program
named it too. A path chosen while the program runs cannot be checked before it
runs, so the grant becomes a directory:

```yaml
permissions:
  fs_read: ["./"]
```

Keep the literal grant and the checker refuses the computed path:

````midad check:E0300
---
midad: "0.1"
module: report
permissions:
  fs_read: ["notes.txt"]
---

```command:report
let path = at(args, 0);
print(read_file(path));
```
````

Here is the tool with the command, run on the notes file, on a file that does
not exist, and with no argument at all:

````midad cmd report.md report notes.txt
---
midad: "0.1"
module: report
permissions:
  fs_read: ["./"]
---

# notes report

```fn
function counts(text: string): map {
  let lines = split(trim(text), "\n");
  let words = 0;
  for line in lines {
    for word in split(line, " ") {
      if word != "" {
        words = words + 1;
      }
    }
  }
  return {"lines": len(lines), "words": words};
}
```

```command:report
if len(args) == 0 {
  print("usage: midad run report.md report <file>");
} else {
  let path = at(args, 0);
  let text = read_file(path);
  if is_none(text) {
    print("cannot read " + path);
  } else {
    print(json.stringify(counts(unwrap_or(text, ""))));
  }
}
```
````
```output
{"lines":3,"words":21}
```

````midad cmd report.md report missing.txt
````
```output
cannot read missing.txt
```

````midad cmd report.md report
````
```output
usage: midad run report.md report <file>
```

The read happens once, into `text`, and the option is checked once. That is why
the counts function takes the text rather than the path: a function that reads
files can fail in two places, and a function that takes a string fails in none.

## Step 4: ask an endpoint for the counts

Now the same program grows a second command, `remote`, which fetches the counts
from an HTTP endpoint instead of reading a file. `http_get` answers an option
too: the body as a string when the request worked, `None` when it did not.

```yaml
permissions:
  fs_read: ["./"]
  net: ["http://127.0.0.1:18820/counts.json"]
```

The URL is written into the program, and the grant names the same URL. A URL
built while the program runs needs `net: ["*"]` or a prefix that ends after the
host, so keeping it literal keeps the grant small.

````midad cmd report.md remote
---
midad: "0.1"
module: report
permissions:
  fs_read: ["./"]
  net: ["http://127.0.0.1:18820/counts.json"]
---

# notes report

```fn
function counts(text: string): map {
  let lines = split(trim(text), "\n");
  let words = 0;
  for line in lines {
    for word in split(line, " ") {
      if word != "" {
        words = words + 1;
      }
    }
  }
  return {"lines": len(lines), "words": words};
}
```

```command:report
if len(args) == 0 {
  print("usage: midad run report.md report <file>");
} else {
  let path = at(args, 0);
  let text = read_file(path);
  if is_none(text) {
    print("cannot read " + path);
  } else {
    print(json.stringify(counts(unwrap_or(text, ""))));
  }
}
```

```command:remote
let body = http_get("http://127.0.0.1:18820/counts.json");
if is_none(body) {
  print("no answer from the server");
} else {
  let counts = json.parse(unwrap_or(body, ""));
  print("lines: " + str(get(counts, "lines")));
  print("words: " + str(get(counts, "words")));
}
```
````
```output
no answer from the server
```

Nothing is listening on that address yet, so that line is the honest answer, and
it is the answer `http_get` gives for a refused connection, a 404 and a server
that never replied alike. `json.parse` turns the body back into a map, and `get`
reads one key from it.

Step 5 builds the server, and then the same command prints counts.

## Step 5: publish the counts, then ask again

A `route:` block answers an HTTP request. The fence names the method and the
path, `respond(status, body)` serialises the map as JSON, and the `listen` grant
names the address the program binds.

````midad serve publish.md
---
midad: "0.1"
module: publish
permissions:
  fs_read: ["./"]
  listen: ["127.0.0.1:18820"]
---

# publish the counts

```fn
function counts(text: string): map {
  let lines = split(trim(text), "\n");
  let words = 0;
  for line in lines {
    for word in split(line, " ") {
      if word != "" {
        words = words + 1;
      }
    }
  }
  return {"lines": len(lines), "words": words};
}
```

```route:GET /counts.json
let text = unwrap_or(read_file("notes.txt"), "");
return respond(200, counts(text));
```
````
```requests
GET /counts.json
midad report.md remote
```
```output
GET /counts.json -> 200 {"lines":3,"words":21}
$ midad run report.md remote
lines: 3
words: 21
```

The first request comes from outside, the second from the command built in step
4, run against the server while it is up. Two programs, one answer.

They share no code, and they do not need to. They agree on an address and on a
JSON shape, which is the same thing two programs in any language agree on. The
counts function is written twice here because the tool is one file and the
server is another; [Modules and imports](../handbook/modules.md) is how you
would share it instead.

## What runs where

Every block on this page ran under `midad run`, which interprets the program.
Here is what the other two ways of running it do with these two files, on
version 0.7.0.

`midad build report.md` bundles the interpreter and the source into one
executable. It says so, and the executable runs the same command:

```console
$ midad build report.md -o report
built report (interpreter + source bundle; not a native compile)
$ ./report report notes.txt
{"lines":3,"words":21}
```

`--native-all` does not cover this program yet, and the tool says which part it
could not compile:

```console
$ midad build report.md --native-all -o report
no native build for this program: the C backend does not cover it (the C backend
does not cover this yet: argument 1 of `split` has the wrong type is not
supported there), and the Cranelift backend refused it too (unsupported in
native subset: call to non-native function json.parse in native subset (in
function `midad_cmd_remote`)); `midad run` runs it in the interpreter
```

The server is the same story from a different direction. Routes stay
interpreted, and `midad` says so when it starts:

```console
$ midad run publish.md --listen 127.0.0.1:18820
midad: route handlers stay interpreted: no route in this program names a
function to compile, so there is nothing to compile
midad: listening on http://127.0.0.1:18820
```

`--native-all` on `publish.md` refuses as well: a native build serves a route
only when a named handler answers it (`handler: name`), not an inline body, and
the Cranelift backend cannot serve HTTP at all.

So: write the program as an interpreted file while you build it, bundle it when
you want one executable to copy somewhere, and read
[Limits](../limits.md) before you plan around a native build.

## Checkpoint

- What does `read_file` answer when the file is missing, and what does the tool
  do with that answer?
- Why does the grant become `fs_read: ["./"]` in step 3 when it was
  `fs_read: ["notes.txt"]` in step 1?
- What exactly do the tool and the server agree on?
