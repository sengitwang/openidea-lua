# Lua for OpenIDEA

Editor support for the [Lua](https://www.lua.org/) language (`.lua`) in [OpenIDEA](https://github.com/l0ng-ai/openidea), following the OpenIDEA plugin conventions (`plugin.toml` manifest + Rust/WASM component).

Repository: <https://github.com/sengitwang/openidea-lua> · Publisher: [`sengitwang`](https://github.com/sengitwang) · Plugin id: `sengitwang.lua`

## Features

- **File type**: detects `.lua` files (language id `lua`), with `--` line comments, `--[[ ... ]]` block comments and 4-space indentation.
- **Syntax highlighting**: keywords and constants, short strings with escapes, long strings (`[[ ... ]]`, `[==[ ... ]==]`), long comments, numbers (decimal, hex, exponents), standard-library tables and members, call expressions, operators and punctuation.
- **Structure view**: functions (including dotted names like `M.add`), `local function` and `local` variables appear in the outline, nested under their enclosing function.
- **Folding**: function/if/for/while/do/repeat blocks fold, and multi-line comments and long strings fold.
- **Completion**:
  - after `.` or `:` on a standard-library table (`math.`, `string.`, `table.`, `io.`, `os.`, `coroutine.`, `debug.`, `utf8.`) — members with one-line documentation;
  - plain context — keywords with docs, declared locals and functions, standard-library tables and code snippets (`function`, `forin`, `pcall`, ...).
- **Hover docs**: Lua keywords, standard-library tables and members (`math.floor` — 向下取整), and declared local functions/variables show their header.
- **Go to Declaration** (Ctrl+B): jumps from a name to its `function` / `local function` / `local` declaration in the same document, including dotted names (`obj:method` → `function obj.method`).
- **Document highlights** (Ctrl+Shift+F7): all whole-word occurrences of the identifier at the caret.
- **Diagnostics (squiggles)**: unclosed blocks (missing `end`), stray `end` / `until`, unbalanced or mismatched `( ) [ ] { }` — all string/comment aware, with "did you mean"-free clear messages.
- **Quick fixes (Alt+Enter)**: insert the missing `end` or closing bracket, remove a stray closer, replace a mismatched delimiter.
- **Ctrl+W selection ranges**: word → table constructor → enclosing block.

No language server is needed for any of these, and the plugin requests **no capabilities** — everything works on the text of the open document.

## Installation

- From the OpenIDEA plugin marketplace: **Settings › Plugins › Marketplace**, search **Lua**, install.
- Or download the `.oiplugin` from the [Releases](https://github.com/sengitwang/openidea-lua/releases) page and use **Settings › Plugins › gear menu › Install from plugin package file…**.

## Requirements

- OpenIDEA with plugin API `^1.14` (SDK v0.1.50).
- For building: Rust via rustup, with the `wasm32-wasip2` target.

## Build, test and load

```sh
cargo test                 # 17 unit tests, including a multibyte fuzz loop
cargo build --release --target wasm32-wasip2
```

Then link or install into OpenIDEA (see the plugin docs). Documents larger than 256 KiB skip syntax analysis to keep editing responsive.

## Roadmap

- 0.2.0: cross-file Go to Definition via `require` paths (`project.read`), signature help for stdlib calls, more diagnostics (unused locals, shadowing).

## License

MIT
