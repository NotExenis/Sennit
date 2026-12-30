# Writing extensions

An extension adds to the editor without changing the app: a color **theme**, **snippets**,
**code completion**, **hover** text, **go to definition**, and **commands** (in the command
picker and the explorer's right-click menu, with their own **settings** and **keyboard
shortcuts**). It can also bring **programs for the pane** and tell Claude how to use them. It is a folder. Anyone can write one, and the app checks it before installing it.

## Quick start

```sh
cd extensions-sdk
./build-example.sh          # compiles examples/hello to WebAssembly (ext.wasm)
```

In the app: **Extensions** (puzzle icon) -> **From folder...** -> pick `extensions-sdk/examples/hello`.
You see what it contains and what it is allowed to do, then choose **Install**.

To write your own: copy `extensions-sdk/examples/hello`, change `extension.toml`, edit
`src/lib.rs`, rebuild. An extension with only a theme and/or snippets needs no code at all:
leave out the `[wasm]` section.

## Layout

```
my-extension/
  extension.toml          required
  themes/ocean.json       optional, listed in the manifest
  snippets/rust.json      optional, listed in the manifest
  ext.wasm                optional, the compiled code
  README.md, LICENSE      optional, shown/kept
```

Only the manifest, the files it lists, and top-level README / LICENSE / NOTICE are installed.
Everything else in the folder (your Rust source, build files, other docs) is ignored: never
copied and never run. A git repository can therefore hold the source and the built `ext.wasm`.

## extension.toml

```toml
id = "yourname.ocean"          # publisher.name: lowercase letters, digits, hyphens
name = "Ocean"
version = "1.0.0"              # major.minor.patch
author = "Your Name"
license = "MIT"                # optional
description = "A calm blue theme and Rust snippets."   # optional, one line
api = 2                        # the extension API this was written for

[contributes]
themes = [{ name = "Ocean Dark", file = "themes/ocean.json" }]
snippets = [{ language = "rust", file = "snippets/rust.json" }]    # "*" = every language
completions = { languages = ["rust"] }                              # needs [wasm]
hover = { languages = ["rust"] }                                    # needs [wasm], api = 2
definitions = { languages = ["rust"] }                              # needs [wasm], api = 2
commands = [
  # ids must start with your extension id and a dot
  { id = "yourname.ocean.hello", title = "Ocean: say hello", menus = ["palette", "explorer"], when = "ext:rs" },
]
keybindings = [{ command = "yourname.ocean.hello", key = "secondary-shift-h" }]   # api = 2

[[contributes.settings]]                                                          # api = 2
key = "name"
type = "text"
title = "Name"
description = "Who to greet."
default = "world"

[wasm]
module = "ext.wasm"
permissions = ["ui.notify", "completions", "commands", "hover", "definitions"]
```

`when` (explorer menu only): `any` (default), `file`, `dir`, or `ext:<extension>` such as `ext:rs`.

### API versions

| `api` | Adds |
|-------|------|
| 1     | Themes, snippets, completions, commands |
| 2     | `contributes.settings`, `contributes.keybindings`, the host function `setting`, `contributes.hover`, `contributes.definitions`, tab stops in completions |
| 3     | [`[panes]`](#programs-for-the-pane) and `requires` |

Older extensions install and run as before; there is no need to change them. Use a newer version
only if you need what it adds: versions of Sennit from before it refuse such an extension.

## Settings

Each setting needs `key`, `type`, `title` and `default`; `description` is optional. The user
edits them on the extension's card (**Extensions** -> **Settings**), and they need a `[wasm]`
module that reads them.

| `type`    | `default`          | More |
|-----------|--------------------|------|
| `boolean` | `true` / `false`   | |
| `text`    | one line of text   | at most 1000 characters |
| `number`  | a whole number     | optional `min` and `max` |
| `choice`  | an option's value  | `options = [{ value = "a", label = "First" }, ...]`, 2 to 20 of them |

```toml
[[contributes.settings]]
key = "lines"               # lowercase letters, digits, - and _, at most 40
type = "number"
title = "Stamp lines"
description = "How often the review stamp is repeated."
default = 1
min = 1
max = 5
```

Your code reads the value in effect with `ide::setting("lines")`, or `setting_bool` and
`setting_number`. A change counts from the next call on. A saved value that no longer fits what
your manifest declares (another type, a removed option, a narrower range) counts as not set: you
get the default. You can only read settings your own manifest declares. Values are kept as plain
text in the app's database and are deleted when the user removes the extension: do not ask for
passwords or keys.

## Keyboard shortcuts

`keybindings` suggests one shortcut for a command of your own. Write it in lowercase: `ctrl`,
`alt`, `shift` and `secondary` (Cmd on macOS, Ctrl elsewhere), joined with `-`, then a letter,
digit, symbol, `f1` to `f24`, `up`, `down`, `left`, `right`, `home`, `end`, `pageup`, `pagedown`,
`insert`, `delete`, `space` or `enter`. Two steps are separated by a space: `ctrl-k ctrl-h`.
Every step needs `ctrl` or `secondary`, unless it is an F-key or `alt` with a named key.

It is only a suggestion:
- A shortcut the app, its text boxes or the user already use stays theirs, and so does the start
  of a longer one. Between two extensions, the one installed first keeps it. The review screen,
  the extension's card and Settings > Keyboard show who has the keys.
- The user can change, remove or add a shortcut for any extension command in Settings > Keyboard.
- Inside the terminal the keys go to the shell.

A command started by a shortcut gets an empty `arg`.

## Permissions

Code can only do what its manifest lists **and** the user approved when installing. The
review screen shows each one in plain words with its risk level.

| Permission        | Risk   | Allows |
|-------------------|--------|--------|
| `ui.notify`       | low    | Show a short message |
| `completions`     | low    | Offer completions while typing |
| `commands`        | low    | Add commands to the picker and explorer menu |
| `hover`           | low    | Show information about the code the user points at |
| `definitions`     | low    | Say where "Go to definition" leads: the same file, or one in the open folder |
| `editor.read`     | medium | Read the text and path of the file being edited |
| `editor.edit`     | medium | Insert text into the file being edited |
| `workspace.read`  | medium | Read files inside the open folder |
| `workspace.write` | high   | Create/overwrite files inside the open folder |

A request for completions, hover or a definition includes the file's path and the line in
question; the rest of the file needs `editor.read`. Reading its own settings needs no permission, only their declaration in the manifest.

Two more follow from `[panes]`, and a module cannot ask for them: `panes.programs` (high, runs programs on the
computer) and `panes.instructions` (medium, tells Claude how to work).

There is **no** permission that gives a module the network, programs, or files outside the open
folder: the sandbox does not offer them. Local folders only (not remote ones) for the
`workspace.*` permissions. `workspace.write` never writes into places other tools run code
from: any path with a `.git`, `.hg`, `.svn`, `.husky`, `.githooks`, `.claude`, `.cursor`,
`.codex`, `.vscode`, `.idea`, `.envrc` or `.gitmodules` part is refused.

## Contribution formats

**Themes** use the app's own theme format. Copy `crates/ui/assets/theme.json` as a starting
point: `{ "name", "themes": [ { "name", "mode": "dark"|"light", "colors": {...}, "highlight": {...}, "terminal": {...} } ] }`.
Terminal colors you leave out come from the default theme, and colors the user picked in Settings > Appearance win over yours.
Colors are `#rgb`, `#rrggbb`, `#rrggbbaa`, `white`/`black`/`transparent`, or palette names like
`neutral-950` (optionally `/opacity`). Sizes and shapes belong to the app, not to themes.

**Snippets** use VS Code's JSON format:
`{ "Name": { "prefix": "fn" | ["fn", "func"], "body": "text" | ["line", "line"], "description": "..." } }`.
See [Tab stops](#tab-stops).

**Completions, hover, definitions and commands** are handled by your WebAssembly module (below).

### Tab stops

Snippet files, and completions marked as snippets, can stop the cursor at places to fill in:

| Write            | For |
|------------------|-----|
| `$1`, `$2` ...   | A stop, visited in this order |
| `${1:name}`      | A stop with text that is selected, so typing replaces it. It may contain other stops |
| `${1\|one,two\|}` | The same with the first choice (there is no menu of choices) |
| `$0`             | Where the cursor ends up; without it, behind the snippet |
| `\$`             | A dollar sign |

Tab goes to the next stop and Shift+Tab to the one before. A number used more than once is typed
in all its places at the same time. It ends at `$0`, with Escape, when the text is changed anywhere
else, or when Tab is pressed with the cursor outside the stop. Variables such as `$TM_FILENAME`
disappear (`${NAME:default}` becomes its default), and a malformed snippet is inserted as it can
best be read. The first unescaped `}` closes a placeholder, so write `\}` for one inside.

## The WebAssembly module

Write it in Rust with the SDK (`extensions-sdk/sdk`), or in anything that compiles to a core
WebAssembly module (`wasm32-unknown-unknown`). With the SDK:

```rust
use sennit_ext_sdk::{self as ide, CompletionItem, CompletionRequest, Hover, Location, PositionRequest};

ide::export_extension!(completions = complete, hover = hover, definition = define, command = run);

fn complete(req: &CompletionRequest) -> Vec<CompletionItem> {
    if req.prefix.starts_with("he") {
        vec![CompletionItem::new("hello").snippet("println!(\"${1:hello}\");$0").kind("snippet")]
    } else { vec![] }
}

fn hover(req: &PositionRequest) -> Option<Hover> {
    (req.word == "hello").then(|| Hover::text("A greeting.").code("fn hello()"))
}

fn define(req: &PositionRequest) -> Option<Location> {
    (req.word == "hello").then(|| Location::in_file("src/hello.rs", 0))    // or Location::here(line, column)
}

fn run(command_id: &str, arg: &str) -> Result<(), String> {
    ide::notify("Hello!");     // needs ui.notify
    Ok(())
}
```

`arg` is the clicked entry's path **relative to the open folder** for the explorer menu (empty
for the folder itself), otherwise empty. Host functions: `log`, `notify`, `doc_text`,
`doc_path`, `insert_text`, `read_file`, `write_file`, `setting`. `insert_text` and `write_file` take effect
after your handler returns, applied by the app. They, `notify` and `log` do nothing in completions,
hover and definitions.

**Completions**: `insert(text)` inserts plain text, `snippet(body)` a snippet with
[tab stops](#tab-stops) (at most 8 KB).

**Hover** gives some `code` (colored in the file's language), some `text`, or both, at most 4 KB
each. Both are plain: Markdown, links and pictures are shown as they are written. When a language
server has something to show too, yours comes below it.

**Definitions** are asked only when no language server knows the answer (Go to definition with F12,
or Ctrl and a click). The first extension with an answer decides. A path is relative to the open
folder and must be an existing file really inside it: `..`, absolute paths and symlinks that lead
out are ignored. In remote folders only the file itself can be the target. Lines and columns
count from 0, columns in characters; in another file the cursor goes to the start of the line.

These calls happen while the user points and types: they have a tenth of a command's budget, and
lines longer than 16 KB are not sent for hover and definitions.

### Raw interface (no SDK)

Imports, all from the module `ide`, strings are UTF-8 as `(ptr, len)` in your memory:
`log(i32,i32)`, `notify(i32,i32)`, `doc_text(dst,cap)->i32`, `doc_path(dst,cap)->i32`,
`insert_text(i32,i32)->i32`, `read_file(path,len,dst,cap)->i32`, `write_file(path,len,data,len)->i32`,
`setting(key,len,dst,cap)->i32` (API 2). The ones with `dst,cap` return the full length, or a negative
error; `setting` gives `true`/`false`, the number in digits, the text, or the option's `value`, and -1
for a key the manifest does not declare.
Exports: `memory`; `ide_alloc(size)->ptr` (the host copies inputs there); `ide_completions(ptr,len)->i64`
(input JSON `{language,prefix,line_text,line,column,path}`, returns `(ptr<<32)|len` of a JSON array of
`{label, insert_text?, snippet?, detail?, kind?}`, or 0; `snippet: true` gives `insert_text` tab stops);
`ide_hover(ptr,len)->i64` and `ide_definition(ptr,len)->i64` (API 2; input JSON
`{language,word,line_text,line,column,path}`, return the same way `{code?, text?}` and
`{path?, line, column?}`, or 0); `ide_command(id_ptr,id_len,arg_ptr,arg_len)->i32`
(0 = success). Each call runs in a **fresh instance**: keep no state between calls.

## Programs for the pane

An extension can bring finished [pane programs](PANES.md) and tell Claude what they are for. This is the only
code of an extension that runs as a program on the computer, and the review says so. It has **no internet**, and on Windows only
[a few folders](PANES.md#what-a-program-cannot-do).

```toml
id = "yourname.lab"
name = "Lab"
version = "0.1.0"
author = "You"
api = 3
requires = ["sennit.panes"]    # does nothing without these extensions

[panes]
instructions = "agent.md"      # Claude is told this in every chat that has the pane. At most 8 KB
programs = ["lab"]             # folders with a pane.toml
folders = ["shared"]           # more folders the programs need
```

The folders are installed with everything in them, except hidden files and `__pycache__`. They may hold `py`,
`js` and `csv` beside the usual types, but no executables or libraries. What else a program needs, such as
Python packages, the user has to install: say so in the description.

- **Panes** (`sennit.panes`) comes with the app and lets Claude open and write programs. Without it, or while it is
  off, Claude is told nothing about the pane, and an extension that requires it is off too. Programs find its Python
  helper with `import sennit_pane`.
- **Starting:** the programs are in the list under Settings > Panes. The user sees the exact command and is asked before
  the first start, also when Claude wants to open one, and again when the command changes.
- **Files:** those of the extension never change: they are checked before every start, and a program whose files
  changed does not start. Write to `data_dir`. If Claude is to add things to your program, give it a tool for that.
- **Instructions:** keep them short, as they cost tokens in every message. Say when to use the program and what to
  watch out for; what each tool does belongs in the tool.

`[panes.kit]` is what makes an extension do what Panes does: `guide` and `drawing` (texts Claude reads before it writes a
program) and `helper` (the folder of a Python package that is copied beside each program). Only one is used at a
time. To change how Claude uses the pane, copy `pane-sdk`, give it another id and switch Panes off.

## Safety: what is checked

At install (nothing is installed if any of this fails):
- The manifest is valid, ids are well-formed, command ids carry your extension id.
- At most 30 settings and 50 shortcuts, of known types, with titles without control or invisible
  characters and defaults that fit; shortcuts only for your own commands.
- Only the manifest, listed files and README/LICENSE are used; they must be regular files (no
  symlinks), of an allowed type (`toml json md txt wasm`, and `py js csv` in the folders of `[panes]`), within size limits (4 MB module,
  1 MB other files, 16 MB total).
- Themes and snippets parse and look sane. Texts for Claude have no invisible characters.
- The module is valid WebAssembly, imports **only** the functions above (no WASI), every
  import is covered by a permission in the manifest (`setting`: by declared settings and `api = 2`),
  it exports `memory` and the handlers it
  declares, and its memory is bounded.
- A SHA-256 of every installed file is recorded; the files are re-checked every time the app
  loads them. Edited or added files disable the extension until it is reinstalled.

At run time: a fuel (instruction) budget per call, a memory cap, output size caps, file access
only inside the open folder (symlinks that leave it are refused), and an extension that fails
five times in a row is switched off.

## Install sources

*From folder* and *From git* (https or ssh URL; the repository must contain one `extension.toml`).
Git installs remember their URL: the **Update** button fetches again and re-runs every check,
highlighting any permission the new version adds. The shortcuts it suggests are listed every time;
what the user chose for its settings and shortcuts stays.

## Not there yet

Language servers, state kept between calls, and remote-folder file access.
