//! Lua language support for OpenIDEA.
//!
//! File detection, comments and indentation come from `languages/lua.toml`.
//! This component exports a hand-written lexer as the `syntax-provider` (flat
//! highlight tokens, structure symbols and folds), a completion/definition
//! provider, hover documentation for keywords and the standard library,
//! document-highlights and selection ranges, and block diagnostics
//! (unclosed/extra `end`, unbalanced brackets) with quick fixes. None of
//! these need a language server. Offsets are UTF-8 byte offsets, as required
//! by the plugin API.

use std::ops::Range;

use openidea_plugin::diagnostics::DiagnosticsProvider;
use openidea_plugin::hover::{Hover, HoverProvider};
use openidea_plugin::language_features::{Highlight as DocHighlight, LanguageFeatures};
use openidea_plugin::providers::{CodeAction, CompletionItem, CompletionKind, Document, Providers};
use openidea_plugin::syntax::{Fold, FoldKind, Highlight, Symbol, SymbolKind, SyntaxProvider, Token};
use openidea_plugin::text::{offset, position};
use openidea_plugin::{Diagnostic, Error, Invocation, Location, Plugin, Position, Range as EditorRange, Severity, TextEdit};

const MAX_SYNTAX_BYTES: usize = 256 << 10;
const MAX_SYNTAX_TOKENS: usize = 16_384;

/// Lua keywords.
const KEYWORDS: &[&str] = &[
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if", "in",
    "local", "nil", "not", "or", "repeat", "return", "then", "true", "until", "while",
];

/// Keywords that behave like constants.
const CONSTANTS: &[&str] = &["false", "nil", "true"];

/// Standard-library tables and their members with one-line docs.
const STDLIB: &[(&str, &[(&str, &str)])] = &[
    ("string", &[
        ("byte", "字符串第 i 个字节的数值"),
        ("char", "把若干字节值拼成字符串"),
        ("find", "查找子串，返回起止下标（可用模式）"),
        ("format", "按 printf 风格格式化字符串"),
        ("gmatch", "返回模式匹配的迭代器"),
        ("gsub", "全局替换匹配的子串，返回新串与替换次数"),
        ("len", "字符串长度（#s 的函数形式）"),
        ("lower", "转小写"),
        ("match", "按模式匹配，返回捕获"),
        ("rep", "重复字符串 n 次"),
        ("reverse", "反转字符串"),
        ("sub", "取子串 s.sub(i, j)，支持负下标"),
        ("upper", "转大写"),
    ]),
    ("table", &[
        ("concat", "拼接数组元素为字符串"),
        ("insert", "在 pos 位置插入元素"),
        ("move", "移动一段元素到另一位置"),
        ("pack", "把参数打包成表（含 n 字段）"),
        ("remove", "移除并返回 pos 位置的元素"),
        ("sort", "原地排序，可选比较函数"),
        ("unpack", "把表的数组部分展开为返回值"),
    ]),
    ("math", &[
        ("abs", "绝对值"),
        ("ceil", "向上取整"),
        ("floor", "向下取整"),
        ("fmod", "取模（保留符号）"),
        ("huge", "正无穷大"),
        ("max", "最大值"),
        ("min", "最小值"),
        ("modf", "拆分整数与小数部分"),
        ("pi", "圆周率 π"),
        ("random", "伪随机数，可指定范围"),
        ("randomseed", "设置随机种子"),
        ("sqrt", "平方根"),
        ("tointeger", "转换为整数，失败返回 nil"),
        ("type", "判断数值是 integer 还是 float"),
    ]),
    ("io", &[
        ("close", "关闭文件"),
        ("flush", "刷新默认输出缓冲"),
        ("input", "设置/获取默认输入文件"),
        ("lines", "按行迭代文件内容"),
        ("open", "打开文件，模式 r/w/a/r+/w+/a+ 与 b"),
        ("output", "设置/获取默认输出文件"),
        ("read", "从默认输入读取"),
        ("write", "向默认输出写入"),
        ("stderr", "标准错误流"),
        ("stdin", "标准输入流"),
        ("stdout", "标准输出流"),
    ]),
    ("os", &[
        ("clock", "CPU 时间（秒）"),
        ("date", "格式化日期，支持 *t 与 strftime"),
        ("difftime", "两个时间之差"),
        ("exit", "退出程序"),
        ("getenv", "读环境变量"),
        ("remove", "删除文件"),
        ("rename", "重命名/移动文件"),
        ("time", "当前时间戳（秒）"),
        ("tmpname", "临时文件名"),
    ]),
    ("coroutine", &[
        ("close", "关闭协程"),
        ("create", "创建协程"),
        ("isyieldable", "当前是否可让出"),
        ("resume", "恢复协程执行"),
        ("running", "当前运行的协程"),
        ("status", "协程状态 suspended/running/normal/dead"),
        ("wrap", "包装协程为函数"),
        ("yield", "挂起协程并传值"),
    ]),
    ("debug", &[
        ("getinfo", "函数/栈层信息"),
        ("getlocal", "局部变量的名字与值"),
        ("sethook", "调试钩子"),
        ("traceback", "错误堆栈字符串"),
    ]),
    ("utf8", &[
        ("char", "按码点构造 UTF-8 字符串"),
        ("codepoint", "取字符的码点"),
        ("codes", "迭代字符串的码点"),
        ("len", "UTF-8 字符数"),
        ("offset", "字符与字节的下标换算"),
    ]),
];

/// Keywords, snippets and stdlib members for completion.
const SNIPPETS: &[(&str, &str)] = &[
    ("function", "function ${1:name}(${2:args})\n    $0\nend"),
    ("local", "local ${1:name} = ${2:value}"),
    ("if", "if ${1:condition} then\n    $0\nend"),
    ("ifelse", "if ${1:condition} then\n    $0\nelse\n    \nend"),
    ("for", "for ${1:i} = ${2:1}, ${3:10} do\n    $0\nend"),
    ("forin", "for ${1:k}, ${2:v} in pairs(${3:t}) do\n    $0\nend"),
    ("while", "while ${1:condition} do\n    $0\nend"),
    ("repeat", "repeat\n    $0\nuntil ${1:condition}"),
    ("pcall", "local ok, err = pcall(${1:function})"),
    ("print", "print(${1:message})"),
];

const KEYWORD_DOCS: &[(&str, &str)] = &[
    ("and", "**`a and b`** — a 为假（nil/false）时返回 a，否则返回 b。"),
    ("break", "**`break`** — 跳出当前循环。"),
    ("do", "**`do … end`** — 独立语句块；也用于 `for`/`while` 循环体的开始。"),
    ("else", "**`else`** — if 分支都不成立时执行。"),
    ("elseif", "**`elseif cond then`** — 附加条件分支（不是 else if）。"),
    ("end", "**`end`** — 结束 function/if/for/while/do 块。"),
    ("for", "**`for i = a, b, c do`** 数值循环；**`for k, v in pairs(t) do`** 泛型循环。"),
    ("function", "**`function name(args) … end`** — 定义函数；`local function` 使其局部可见。"),
    ("goto", "**`goto label`** / **`::label::`** — 跳转到标签。"),
    ("if", "**`if cond then … end`** — 条件执行。"),
    ("in", "**`in`** — 泛型 for 中分隔变量列表与迭代器。"),
    ("local", "**`local x = v`** — 声明局部变量/函数。"),
    ("nil", "**`nil`** — 空值类型。"),
    ("not", "**`not x`** — 逻辑取反。"),
    ("or", "**`a or b`** — a 为真返回 a，否则返回 b（常用于默认值）。"),
    ("repeat", "**`repeat … until cond`** — 先执行后判断的循环。"),
    ("return", "**`return v`** — 从函数返回一个或多个值。"),
    ("then", "**`then`** — if/elseif 分支体的开始。"),
    ("true", "**`true`** — 布尔真。"),
    ("false", "**`false`** — 布尔假。"),
    ("until", "**`until cond`** — repeat 循环的结束条件。"),
    ("while", "**`while cond do … end`** — 条件循环。"),
    ("self", "**`self`** — 方法调用（`obj:method()`）时隐式传入的调用者。"),
];

#[derive(Default)]
pub struct Lua;

fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

struct TokenBuilder<'a> {
    text: &'a str,
    out: Vec<Token>,
}

impl<'a> TokenBuilder<'a> {
    fn push(&mut self, range: Range<usize>, kind: Highlight) {
        if range.start < range.end && range.end <= self.text.len() {
            self.out.push(Token { range, kind });
        }
    }
}

/// Count the `=` signs in a long-bracket opener at `text[at..]` (`[=*[`).
/// Returns `Some(level)` when there is a valid opener.
fn long_bracket_level(text: &str, at: usize) -> Option<usize> {
    let b = text.as_bytes();
    if b.get(at) != Some(&b'[') {
        return None;
    }
    let mut i = at + 1;
    while b.get(i) == Some(&b'=') {
        i += 1;
    }
    if b.get(i) == Some(&b'[') {
        Some(i - at - 1)
    } else {
        None
    }
}

/// Find the matching `]=*]` closer for a long bracket opened at `at`.
fn long_bracket_end(text: &str, at: usize, level: usize) -> usize {
    let mut closer = String::from("]");
    for _ in 0..level {
        closer.push('=');
    }
    closer.push(']');
    text[at..].find(&closer).map(|p| at + p + closer.len()).unwrap_or(text.len())
}

/// Lex a whole document into flat highlight tokens.
fn lex(text: &str) -> Vec<Token> {
    let b = text.as_bytes();
    let mut out = TokenBuilder { text, out: Vec::new() };
    let mut i = 0;
    let mut prev_punct = 0u8; // the last punctuation/operator byte emitted
    while i < b.len() {
        let c = b[i];
        // Comments.
        if c == b'-' && text[i..].starts_with("--") {
            let body = i + 2;
            if let Some(level) = long_bracket_level(text, body) {
                let end = long_bracket_end(text, body + level + 2, level);
                out.push(i..end.min(b.len()), Highlight::Comment);
                i = end.min(b.len());
                prev_punct = 0;
                continue;
            }
            let end = text[i..].find('\n').map(|p| i + p).unwrap_or(b.len());
            out.push(i..end, Highlight::Comment);
            i = end;
            prev_punct = 0;
            continue;
        }
        // Long strings.
        if c == b'[' {
            if let Some(level) = long_bracket_level(text, i) {
                let end = long_bracket_end(text, i + level + 2, level);
                out.push(i..end.min(b.len()), Highlight::String);
                i = end.min(b.len());
                prev_punct = 0;
                continue;
            }
        }
        // Quoted strings.
        if c == b'"' || c == b'\'' {
            let s = i;
            i += 1;
            while i < b.len() {
                if b[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if b[i] == c || b[i] == b'\n' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push(s..i.min(b.len()), Highlight::String);
            prev_punct = 0;
            continue;
        }
        // Numbers: hex, decimals, exponents.
        if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(|n| n.is_ascii_digit())) {
            let s = i;
            if c == b'0' && matches!(b.get(i + 1), Some(b'x') | Some(b'X')) {
                i += 2;
                while i < b.len() && (b[i].is_ascii_hexdigit() || b[i] == b'.' || b[i] == b'p' || b[i] == b'P') {
                    i += 1;
                }
            } else {
                while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'.') {
                    i += 1;
                }
                if matches!(b.get(i), Some(b'e') | Some(b'E')) {
                    i += 1;
                    if matches!(b.get(i), Some(b'+') | Some(b'-')) {
                        i += 1;
                    }
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            out.push(s..i, Highlight::Number);
            prev_punct = 0;
            continue;
        }
        // Identifiers and keywords.
        if is_ident_start(c) {
            let s = i;
            while i < b.len() && is_ident(b[i]) {
                i += 1;
            }
            let word = &text[s..i];
            let mut j = i;
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            let kind = if CONSTANTS.contains(&word) {
                Highlight::Constant
            } else if KEYWORDS.contains(&word) {
                Highlight::Keyword
            } else if STDLIB.iter().any(|(t, _)| *t == word) {
                Highlight::Namespace
            } else if (prev_punct == b'.' || prev_punct == b':')
                && STDLIB.iter().any(|(_, ms)| ms.iter().any(|(m, _)| *m == word))
            {
                Highlight::Builtin
            } else if matches!(b.get(j), Some(b'(')) {
                Highlight::FunctionCall
            } else {
                Highlight::Variable
            };
            out.push(s..i, kind);
            prev_punct = 0;
            continue;
        }
        // Operators and punctuation; `...` before `..` before `.`.
        if c == b'.' && text[i..].starts_with("...") {
            out.push(i..i + 3, Highlight::Operator);
            i += 3;
            prev_punct = b'.';
            continue;
        }
        let two = b"==~=<=>=//..::";
        if i + 1 < b.len() && two.contains(&c) && two.contains(&b[i + 1]) {
            let pair = &text[i..i + 2];
            if matches!(pair, "==" | "~=" | "<=" | ">=" | "//" | ".." | "::") {
                out.push(i..i + 2, Highlight::Operator);
                i += 2;
                prev_punct = pair.as_bytes()[1];
                continue;
            }
        }
        if b"()[]{}.:,;".contains(&c) {
            out.push(i..i + 1, Highlight::Punctuation);
            prev_punct = c;
            i += 1;
            continue;
        }
        // Multi-byte UTF-8 bytes are never operators; skip whole characters.
        if c >= 0x80 {
            i += 1;
            while i < b.len() && (b[i] & 0xC0) == 0x80 {
                i += 1;
            }
            continue;
        }
        out.push(i..i + 1, Highlight::Operator);
        prev_punct = c;
        i += 1;
    }
    out.out
}

/// A keyword token in the stream: `(word, byte range)`.
fn keyword_tokens(text: &str, tokens: &[Token]) -> Vec<(&'static str, Range<usize>)> {
    tokens
        .iter()
        .filter(|t| t.kind == Highlight::Keyword)
        .filter_map(|t| {
            let word = &text[t.range.clone()];
            KEYWORDS.iter().find(|k| **k == word).map(|k| (*k, t.range.clone()))
        })
        .collect()
}

/// One opened block for the scanner: kind, start offset, and whether the
/// `do` of a `for`/`while` header has been consumed yet.
struct OpenBlock {
    kind: &'static str,
    start: usize,
    seen_do: bool,
}

/// Scan blocks: `(closed blocks, unclosed openers, stray closers)`.
fn scan_blocks(
    text: &str,
    keywords: &[(&'static str, Range<usize>)],
) -> (Vec<(&'static str, Range<usize>)>, Vec<(&'static str, Range<usize>)>, Vec<(&'static str, Range<usize>)>) {
    let mut closed = Vec::new();
    let mut unclosed = Vec::new();
    let mut stray = Vec::new();
    let mut stack: Vec<OpenBlock> = Vec::new();
    for (word, range) in keywords {
        let word = *word;
        let range = range.clone();
        match word {
            "function" | "if" | "repeat" => stack.push(OpenBlock { kind: word, start: range.start, seen_do: false }),
            "for" | "while" => stack.push(OpenBlock { kind: word, start: range.start, seen_do: false }),
            "do" => {
                if let Some(top) = stack.last_mut() {
                    if (top.kind == "for" || top.kind == "while") && !top.seen_do {
                        top.seen_do = true;
                        continue;
                    }
                }
                stack.push(OpenBlock { kind: "do", start: range.start, seen_do: false });
            }
            "end" => {
                if let Some(top) = stack.pop() {
                    closed.push((top.kind, top.start..range.end));
                } else {
                    stray.push((word, range));
                }
            }
            "until" => {
                if let Some(top) = stack.pop() {
                    closed.push((top.kind, top.start..range.end));
                } else {
                    stray.push((word, range));
                }
            }
            _ => {}
        }
    }
    for top in stack.into_iter().rev() {
        unclosed.push((top.kind, top.start..text.len()));
    }
    (closed, unclosed, stray)
}

/// Names declared in the document: `(name, kind, byte range of the full
/// header)`. Kinds: `function`, `local-function`, `local`, `field`.
fn declared_symbols(text: &str) -> Vec<(String, &'static str, Range<usize>)> {
    let tokens = lex(text);
    let b = text.as_bytes();
    let keywords = keyword_tokens(text, &tokens);
    let mut out = Vec::new();
    for (idx, (word, range)) in keywords.iter().enumerate() {
        if *word != "function" && *word != "local" {
            continue;
        }
        if *word == "local" {
            // `local function name` is handled by the function branch below;
            // plain `local a, b = ...` declares variables.
            let next = keywords.get(idx + 1);
            if next.is_some_and(|(w, _)| *w == "function") {
                continue;
            }
            let after = range.end;
            let mut j = after;
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            if !b.get(j).copied().is_some_and(is_ident_start) {
                continue;
            }
            let name_start = j;
            while j < b.len() && is_ident(b[j]) {
                j += 1;
            }
            let name = &text[name_start..j];
            if KEYWORDS.contains(&name) || name.is_empty() {
                continue;
            }
            // Header up to the end of the line (or `=`).
            let mut head_end = text[name_start..].find('\n').map(|p| name_start + p).unwrap_or(b.len());
            if let Some(eq) = text[name_start..head_end].find('=') {
                head_end = name_start + eq;
            }
            out.push((name.to_string(), "local", name_start..head_end.min(b.len())));
            continue;
        }
        // `function [local] name(a, b) …` — parse the dotted name chain.
        let mut j = range.end;
        while j < b.len() && b[j].is_ascii_whitespace() {
            j += 1;
        }
        if b.get(j) == Some(&b'(') {
            continue; // anonymous function
        }
        let name_start = j;
        while j < b.len() && (is_ident(b[j]) || b[j] == b'.' || b[j] == b':') {
            j += 1;
        }
        let name = text[name_start..j].trim_end_matches(['.', ':']);
        if name.is_empty() || name.bytes().any(|c| !is_ident(c) && c != b'.' && c != b':') {
            continue;
        }
        let kind = if idx > 0 && text[..name_start].trim_end().ends_with("local") {
            "local-function"
        } else {
            "function"
        };
        // Header through the closing `)` of the parameter list.
        let head_end = text[j..].find(')').map(|p| j + p + 1).unwrap_or(j);
        out.push((name.to_string(), kind, name_start..head_end.min(b.len())));
    }
    out
}

/// Structure view symbols and fold ranges.
fn structure(text: &str) -> (Vec<Symbol>, Vec<Fold>) {
    if text.len() > MAX_SYNTAX_BYTES {
        return (Vec::new(), Vec::new());
    }
    let tokens = lex(text);
    let keywords = keyword_tokens(text, &tokens);
    let line_starts: Vec<usize> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(at, _)| at + 1))
        .collect();
    let line_at = |at: usize| (line_starts.partition_point(|start| *start <= at) - 1) as u32;

    let mut symbols: Vec<Symbol> = Vec::new();
    for (name, kind, header) in declared_symbols(text) {
        let (symbol_kind, detail) = match kind {
            "function" | "local-function" => (SymbolKind::Function, Some("function".to_string())),
            "local" => (SymbolKind::Variable, Some("local".to_string())),
            _ => (SymbolKind::Variable, None),
        };
        let parent = symbols
            .iter()
            .enumerate()
            .rev()
            .find(|(_, s)| s.kind == SymbolKind::Function && s.range.start < header.start && s.range.end > header.start)
            .map(|(i, _)| i);
        symbols.push(Symbol {
            name,
            detail,
            kind: symbol_kind,
            range: header.clone(),
            name_range: header,
            parent,
        });
    }

    let mut folds = Vec::new();
    let (closed, _, _) = scan_blocks(text, &keywords);
    for (_, range) in closed {
        let (start_line, end_line) = (line_at(range.start), line_at(range.end));
        if end_line > start_line {
            folds.push(Fold { start_line, end_line, kind: FoldKind::Region });
        }
    }
    for token in &tokens {
        if token.kind != Highlight::Comment && token.kind != Highlight::String {
            continue;
        }
        if token.range.end - token.range.start < 2 || !text[token.range.clone()].contains('\n') {
            continue;
        }
        let (start_line, end_line) = (line_at(token.range.start), line_at(token.range.end));
        if end_line > start_line {
            folds.push(Fold { start_line, end_line, kind: FoldKind::Comment });
        }
    }
    (symbols, folds)
}

/// Word around the caret (identifier bytes only).
fn word_at(text: &str, offset_at: usize) -> Option<(usize, usize)> {
    let b = text.as_bytes();
    if offset_at > b.len() {
        return None;
    }
    let mut start = offset_at;
    while start > 0 && is_ident(b[start - 1]) {
        start -= 1;
    }
    let mut end = offset_at;
    while end < b.len() && is_ident(b[end]) {
        end += 1;
    }
    (start < end).then_some((start, end))
}

/// The dotted/colon member chain ending at `offset_at`, e.g. `math.floor`
/// or `obj:method`. Returns the chain text and the range of the whole chain.
fn member_chain_at(text: &str, offset_at: usize) -> Option<(String, Range<usize>)> {
    let b = text.as_bytes();
    let mut start = offset_at;
    while start > 0 && (is_ident(b[start - 1]) || b[start - 1] == b'.' || b[start - 1] == b':') {
        start -= 1;
    }
    let mut end = offset_at;
    while end < b.len() && (is_ident(b[end]) || b[end] == b'.' || b[end] == b':') {
        end += 1;
    }
    if start >= end {
        return None;
    }
    let chain = &text[start..end];
    chain.contains(['.', ':']).then(|| (chain.to_string(), start..end))
}

/// Hover docs for keyword / constant / stdlib table / stdlib member.
fn reference_doc(word: &str) -> Option<String> {
    if let Some((_, doc)) = KEYWORD_DOCS.iter().find(|(k, _)| *k == word) {
        return Some(doc.to_string());
    }
    if let Some((table, members)) = STDLIB.iter().find(|(t, _)| *t == word) {
        let list = members.iter().map(|(m, _)| format!("`{table}.{m}`")).collect::<Vec<_>>().join("、");
        return Some(format!("**标准库 `{table}`**\n\n{list}"));
    }
    for (table, members) in STDLIB {
        if let Some((_, doc)) = members.iter().find(|(m, _)| *m == word) {
            return Some(format!("**`{table}.{word}`** — {doc}"));
        }
    }
    None
}

fn declared_header(text: &str, name: &str) -> Option<(Range<usize>, &'static str)> {
    declared_symbols(text)
        .into_iter()
        .find(|(n, _, _)| n == name)
        .map(|(_, kind, range)| (range, kind))
}

fn push_item(items: &mut Vec<CompletionItem>, label: &str, kind: CompletionKind, detail: Option<String>, replace: &EditorRange) {
    if items.iter().any(|i| i.label == label) {
        return;
    }
    let mut item = CompletionItem::new(label, kind);
    item.detail = detail;
    item.replace = Some(replace.clone());
    items.push(item);
}

fn completion_items(text: &str, offset_at: usize) -> Vec<CompletionItem> {
    if text.len() > 128 << 10 || offset_at > text.len() {
        return Vec::new();
    }
    let b = text.as_bytes();
    let start = (0..offset_at).rev().take_while(|&i| is_ident(b[i])).last().unwrap_or(offset_at);
    let end = (offset_at..text.len()).take_while(|&i| is_ident(b[i])).last().map_or(offset_at, |i| i + 1);
    let replace = EditorRange::new(position(text, start), position(text, end));
    let prefix = &text[start..offset_at];

    let mut items: Vec<CompletionItem> = Vec::new();

    // Member context: `word.` / `word:` — stdlib members or declared names.
    let chain = member_chain_at(text, start).map(|(c, _)| c);
    if let Some(chain) = chain {
        let root = chain.split(['.', ':']).next().unwrap_or("").to_string();
        let trailing = chain[root.len()..].chars().filter(|c| *c == '.' || *c == ':').count();
        if trailing == 1 {
            if let Some((_, members)) = STDLIB.iter().find(|(t, _)| *t == root) {
                for (member, doc) in members.iter() {
                    if member.starts_with(prefix) {
                        let mut item = CompletionItem::new(member, CompletionKind::Method);
                        item.detail = Some(format!("{root}.{member}"));
                        item.documentation = Some(doc.to_string());
                        item.replace = Some(replace.clone());
                        if !items.iter().any(|i| i.label == *member) {
                            items.push(item);
                        }
                    }
                }
                return items;
            }
        }
        for name in declared_symbols(text).into_iter().map(|(n, _, _)| n) {
            if name.starts_with(prefix) && !name.contains(['.', ':']) {
                push_item(&mut items, &name, CompletionKind::Field, None, &replace);
            }
        }
        return items;
    }

    // Plain context: keywords, snippets, declared names and stdlib tables.
    for (word, doc) in KEYWORD_DOCS {
        if word.starts_with(prefix) {
            let mut item = CompletionItem::new(word, CompletionKind::Keyword);
            item.documentation = Some(doc.to_string());
            item.replace = Some(replace.clone());
            items.push(item);
        }
    }
    for name in declared_symbols(text).into_iter().map(|(n, _, _)| n) {
        if name.starts_with(prefix) && !name.contains(['.', ':']) {
            push_item(&mut items, &name, CompletionKind::Variable, None, &replace);
        }
    }
    for (table, members) in STDLIB {
        if table.starts_with(prefix) {
            let count = members.len();
            push_item(&mut items, table, CompletionKind::Module, Some(format!("标准库，{count} 个成员")), &replace);
        }
    }
    for (label, snippet) in SNIPPETS {
        if label.starts_with(prefix) {
            let mut item = CompletionItem::new(label, CompletionKind::Snippet);
            item.insert_text = snippet.to_string();
            item.snippet = true;
            item.replace = Some(replace.clone());
            item.documentation = Some(format!("代码片段：`{snippet}`"));
            items.push(item);
        }
    }
    items
}

// ---- Diagnostics and quick fixes -------------------------------------------------

#[derive(Clone, Debug)]
enum Fix {
    InsertText { text: String, at: usize },
    Remove { range: Range<usize> },
    Replace { range: Range<usize>, text: String },
}

#[derive(Clone, Debug)]
struct Problem {
    range: Range<usize>,
    severity: Severity,
    message: String,
    code: &'static str,
    fix: Option<Fix>,
}

fn problems(text: &str) -> Vec<Problem> {
    let mut out = Vec::new();
    if text.len() > MAX_SYNTAX_BYTES {
        return out;
    }
    let tokens = lex(text);
    let keywords = keyword_tokens(text, &tokens);

    // Unclosed / stray blocks.
    let (_, unclosed, stray) = scan_blocks(text, &keywords);
    for (kind, range) in &unclosed {
        out.push(Problem {
            range: range.start..range.start.min(text.len()),
            severity: Severity::Error,
            message: format!("`{kind}` 块未闭合，缺少对应的 `end`"),
            code: "unclosed-block",
            fix: Some(Fix::InsertText { text: "\nend".into(), at: text.trim_end().len() }),
        });
    }
    for (word, range) in &stray {
        let closer = if *word == "until" { "repeat" } else { "end" };
        out.push(Problem {
            range: range.clone(),
            severity: Severity::Error,
            message: format!("多余的 `{word}`：没有与之配对的 `{closer}` 块"),
            code: "stray-close",
            fix: Some(Fix::Remove { range: range.clone() }),
        });
    }

    // Unbalanced delimiters, skipping strings and comments.
    let mut stack: Vec<(u8, Range<usize>)> = Vec::new();
    for token in &tokens {
        if matches!(token.kind, Highlight::Comment | Highlight::String) || token.range.len() != 1 {
            continue;
        }
        let c = text.as_bytes()[token.range.start];
        match c {
            b'(' | b'[' | b'{' => stack.push((c, token.range.clone())),
            b')' | b']' | b'}' => {
                let opener = match c {
                    b')' => b'(',
                    b']' => b'[',
                    _ => b'{',
                };
                if let Some(top) = stack.pop() {
                    if top.0 != opener {
                        out.push(Problem {
                            range: token.range.clone(),
                            severity: Severity::Error,
                            message: format!(
                                "`{}` 与上面的 `{}` 不匹配",
                                c as char, top.0 as char
                            ),
                            code: "mismatched-delimiter",
                            fix: Some(Fix::Replace {
                                range: token.range.clone(),
                                text: match opener {
                                    b'(' => ")".into(),
                                    b'[' => "]".into(),
                                    _ => "}".into(),
                                },
                            }),
                        });
                    }
                } else {
                    out.push(Problem {
                        range: token.range.clone(),
                        severity: Severity::Error,
                        message: format!("多余的 `{}`：没有与之配对的 `{}`", c as char, opener as char),
                        code: "stray-delimiter",
                        fix: Some(Fix::Remove { range: token.range.clone() }),
                    });
                }
            }
            _ => {}
        }
    }
    for (opener, range) in stack {
        let closer = match opener {
            b'(' => ')',
            b'[' => ']',
            _ => '}',
        };
        out.push(Problem {
            range: range.start..range.start,
            severity: Severity::Error,
            message: format!("`{}` 未闭合，缺少 `{}`", opener as char, closer),
            code: "unclosed-delimiter",
            fix: Some(Fix::InsertText { text: closer.to_string(), at: text.trim_end().len() }),
        });
    }
    out
}

// ---- Providers -------------------------------------------------------------------

impl SyntaxProvider for Lua {
    fn highlights(&mut self, _language: &str, text: &str) -> Vec<Token> {
        if text.len() > MAX_SYNTAX_BYTES {
            return Vec::new();
        }
        let mut tokens = lex(text);
        tokens.truncate(MAX_SYNTAX_TOKENS);
        tokens
    }

    fn outline(&mut self, _language: &str, text: &str) -> Vec<Symbol> {
        structure(text).0
    }

    fn folding(&mut self, _language: &str, text: &str) -> Vec<Fold> {
        structure(text).1
    }
}

impl Plugin for Lua {
    fn run_command(&mut self, id: &str, _ctx: &Invocation, _arg: Option<&str>) -> Result<Option<String>, Error> {
        Err(Error::NotFound(format!("unknown command {id}")))
    }
}

impl DiagnosticsProvider for Lua {
    fn diagnostics(&mut self, doc: &Document) -> Vec<Diagnostic> {
        if doc.language != "lua" {
            return Vec::new();
        }
        problems(&doc.text)
            .into_iter()
            .map(|p| {
                Diagnostic::new(
                    EditorRange::new(position(&doc.text, p.range.start), position(&doc.text, p.range.end)),
                    p.severity,
                    p.message,
                )
                .code(p.code)
            })
            .collect()
    }
}

impl Providers for Lua {
    fn completion(&mut self, doc: &Document, at: Position, _trigger: Option<&str>) -> Vec<CompletionItem> {
        if doc.language != "lua" {
            return Vec::new();
        }
        let Some(offset_at) = offset(&doc.text, at) else {
            return Vec::new();
        };
        completion_items(&doc.text, offset_at)
    }

    /// Alt+Enter quick fixes for the problems reported by `DiagnosticsProvider`.
    fn code_actions(&mut self, doc: &Document, selection: EditorRange) -> Vec<CodeAction> {
        if doc.language != "lua" {
            return Vec::new();
        }
        let Some(sel_start) = offset(&doc.text, selection.start) else {
            return Vec::new();
        };
        let Some(sel_end) = offset(&doc.text, selection.end) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for problem in problems(&doc.text) {
            let Some(fix) = problem.fix else {
                continue;
            };
            if problem.range.end < sel_start || problem.range.start > sel_end {
                continue;
            }
            let edit = match fix {
                Fix::InsertText { text, at } => TextEdit {
                    range: EditorRange::new(position(&doc.text, at), position(&doc.text, at)),
                    text,
                },
                Fix::Remove { range } => TextEdit {
                    range: EditorRange::new(position(&doc.text, range.start), position(&doc.text, range.end)),
                    text: String::new(),
                },
                Fix::Replace { range, text } => TextEdit {
                    range: EditorRange::new(position(&doc.text, range.start), position(&doc.text, range.end)),
                    text,
                },
            };
            out.push(CodeAction {
                title: format!("Lua: {}", problem.message),
                kind: Some("quickfix".into()),
                preferred: true,
                edits: vec![(doc.path.clone(), vec![edit])],
                data: None,
            });
        }
        out
    }

    /// Go to Declaration (Ctrl+B): jump from a name to its `function`,
    /// `local function` or `local` declaration in the same document.
    fn definition(&mut self, doc: &Document, at: Position) -> Vec<Location> {
        if doc.language != "lua" || doc.text.len() > 128 << 10 {
            return Vec::new();
        }
        let Some(offset_at) = offset(&doc.text, at) else {
            return Vec::new();
        };
        let Some((start, end)) = word_at(&doc.text, offset_at) else {
            return Vec::new();
        };
        let before = &doc.text[..start];
        if before.ends_with('.') || before.ends_with(':') {
            // `ns.member` — jump to a declared function with a dotted name.
            let head = &before[..before.len() - 1];
            if let Some((_, _)) = member_chain_at(head, head.len()) {
                let member = &doc.text[start..end];
                if let Some((range, _)) = declared_header(&doc.text, member) {
                    return vec![Location {
                        path: doc.path.clone(),
                        range: EditorRange::new(position(&doc.text, range.start), position(&doc.text, range.end)),
                    }];
                }
            }
            return Vec::new();
        }
        let name = &doc.text[start..end];
        let Some((range, _)) = declared_header(&doc.text, name) else {
            return Vec::new();
        };
        vec![Location {
            path: doc.path.clone(),
            range: EditorRange::new(position(&doc.text, range.start), position(&doc.text, range.end)),
        }]
    }
}

impl HoverProvider for Lua {
    fn hover(&mut self, doc: &Document, at: Position) -> Option<Hover> {
        if doc.language != "lua" || doc.text.len() > 128 << 10 {
            return None;
        }
        let offset_at = offset(&doc.text, at)?;
        let (start, end) = word_at(&doc.text, offset_at)?;
        let word = &doc.text[start..end];
        let range = EditorRange::new(position(&doc.text, start), position(&doc.text, end));

        // `table.member` / `obj:method` — stdlib docs or declared header.
        if let Some((chain, chain_range)) = member_chain_at(&doc.text, offset_at) {
            let root = chain.split(['.', ':']).next().unwrap_or("").to_string();
            let member = chain[root.len()..].trim_start_matches(['.', ':']).to_string();
            if !member.is_empty() && member == word {
                if let Some((_, members)) = STDLIB.iter().find(|(t, _)| *t == root) {
                    if let Some((_, doc_line)) = members.iter().find(|(m, _)| *m == member) {
                        let md = format!("**`{root}.{member}`** — {doc_line}");
                        let r = EditorRange::new(position(&doc.text, chain_range.start), position(&doc.text, chain_range.end));
                        return Some(Hover::new(md).range(r));
                    }
                }
                if let Some((header, kind)) = declared_header(&doc.text, &member) {
                    let header_text = doc.text[header.clone()].trim();
                    let what = if kind.contains("function") { "函数" } else { "变量" };
                    let md = format!("**本地{what}** `{member}`\n\n```lua\n{header_text}\n```");
                    let r = EditorRange::new(position(&doc.text, chain_range.start), position(&doc.text, chain_range.end));
                    return Some(Hover::new(md).range(r));
                }
                return None;
            }
        }

        if let Some(md) = reference_doc(word) {
            return Some(Hover::new(md).range(range));
        }
        if let Some((header, kind)) = declared_header(&doc.text, word) {
            let header_text = doc.text[header.clone()].trim();
            let what = if kind.contains("function") { "函数" } else { "变量" };
            let md = format!("**本地{what}** `{word}`\n\n```lua\n{header_text}\n```");
            return Some(Hover::new(md).range(range));
        }
        None
    }
}

impl LanguageFeatures for Lua {
    /// All whole-word occurrences of the identifier at the caret.
    fn document_highlights(&mut self, doc: &Document, at: Position) -> Vec<DocHighlight> {
        if doc.language != "lua" || doc.text.len() > MAX_SYNTAX_BYTES {
            return Vec::new();
        }
        let Some(offset_at) = offset(&doc.text, at) else {
            return Vec::new();
        };
        let Some((start, end)) = word_at(&doc.text, offset_at) else {
            return Vec::new();
        };
        let word = &doc.text[start..end];
        if KEYWORDS.contains(&word) {
            return Vec::new();
        }
        let b = doc.text.as_bytes();
        let mut out = Vec::new();
        let mut from = 0;
        while let Some(pos) = doc.text[from..].find(word) {
            let at = from + pos;
            let before_ok = at == 0 || !is_ident(b[at - 1]);
            let after = at + word.len();
            let after_ok = b.get(after).is_none_or(|c| !is_ident(*c));
            if before_ok && after_ok {
                out.push(DocHighlight {
                    range: EditorRange::new(position(&doc.text, at), position(&doc.text, after)),
                    kind: "text".into(),
                });
            }
            from = at + word.len();
        }
        out
    }

    /// Expand selection (Ctrl+W): word → table constructor → enclosing block.
    fn selection_ranges(&mut self, doc: &Document, at: Position) -> Vec<EditorRange> {
        if doc.language != "lua" || doc.text.len() > MAX_SYNTAX_BYTES {
            return Vec::new();
        }
        let Some(off) = offset(&doc.text, at) else {
            return Vec::new();
        };
        let text = &doc.text;
        let mut ranges: Vec<EditorRange> = Vec::new();
        let mut push = |range: Range<usize>| {
            if range.start < range.end && range.end <= text.len() {
                ranges.push(EditorRange::new(position(text, range.start), position(text, range.end)));
            }
        };
        if let Some((start, end)) = word_at(text, off) {
            push(start..end);
        }
        // Innermost table constructor `{ … }` containing the caret.
        let tokens = lex(text);
        let mut pairs: Vec<(Range<usize>, u8)> = Vec::new();
        let mut stack: Vec<(u8, usize)> = Vec::new();
        for token in &tokens {
            if matches!(token.kind, Highlight::Comment | Highlight::String) || token.range.len() != 1 {
                continue;
            }
            let c = text.as_bytes()[token.range.start];
            match c {
                b'(' | b'[' | b'{' => stack.push((c, token.range.start)),
                b')' | b']' | b'}' => {
                    if let Some((opener, open_at)) = stack.pop() {
                        let closes = (c == b')' && opener == b'(') || (c == b']' && opener == b'[') || (c == b'}' && opener == b'{');
                        if closes {
                            pairs.push((open_at..token.range.end, opener));
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some((range, opener)) = pairs
            .iter()
            .filter(|(r, _)| r.start < off && off < r.end)
            .filter(|(_, o)| *o == b'{')
            .min_by_key(|(r, _)| r.end - r.start)
        {
            let _ = opener;
            push(range.clone());
        }
        let (closed, _, _) = scan_blocks(text, &keyword_tokens(text, &tokens));
        if let Some((_, range)) = closed
            .into_iter()
            .filter(|(_, r)| r.start <= off && off <= r.end)
            .min_by_key(|(_, r)| r.end - r.start)
        {
            push(range);
        }
        ranges
    }
}

openidea_plugin::register_plugin!(Lua, providers, syntax, hover, diagnostics, language_features);

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(text: &str) -> Document {
        Document {
            path: "C:/proj/t.lua".into(),
            language: "lua".into(),
            version: 0,
            text: text.into(),
        }
    }

    #[test]
    fn lexes_keywords_strings_and_numbers() {
        let text = "local s = \"a\\\"b\" .. 'x' .. [[long\nstr]]\nlocal n = 0x1A + 1.5e-3 + .5\nlocal f = 1";
        let tokens = lex(text);
        let kinds: Vec<Highlight> = tokens.iter().map(|t| t.kind).collect();
        assert!(kinds.contains(&Highlight::Keyword), "{kinds:?}");
        assert_eq!(kinds.iter().filter(|k| **k == Highlight::String).count(), 3);
        assert!(kinds.contains(&Highlight::Number), "{kinds:?}");
        assert!(kinds.contains(&Highlight::Operator), "{kinds:?}");
    }

    #[test]
    fn lexes_comments_and_long_brackets() {
        let text = "-- line\n--[[ multi\nline ]] local x = 1\n--[==[ level\n]==] local y = 2";
        let tokens = lex(text);
        let comments: Vec<&Token> = tokens.iter().filter(|t| t.kind == Highlight::Comment).collect();
        assert_eq!(comments.len(), 3, "{comments:?}");
        let text_slice = |t: &Token| text[t.range.clone()].to_string();
        assert!(text_slice(comments[0]).starts_with("-- line"));
        assert!(text_slice(comments[1]).starts_with("--[[ multi") && text_slice(comments[1]).ends_with("]]"));
        assert!(text_slice(comments[2]).starts_with("--[==[ level") && text_slice(comments[2]).ends_with("]==]"));
    }

    #[test]
    fn lexes_calls_namespaces_and_members() {
        let text = "print(math.floor(1.5))\nstring.format(\"%d\", 3)\nlocal t = {}";
        let tokens = lex(text);
        let slice = |t: &Token| &text[t.range.clone()];
        let calls: Vec<&str> = tokens.iter().filter(|t| t.kind == Highlight::FunctionCall).map(slice).collect();
        assert!(calls.contains(&"print"), "{calls:?}");
        let namespaces: Vec<&str> = tokens.iter().filter(|t| t.kind == Highlight::Namespace).map(slice).collect();
        assert!(namespaces.contains(&"math"), "{namespaces:?}");
        assert!(namespaces.contains(&"string"), "{namespaces:?}");
        let builtins: Vec<&str> = tokens.iter().filter(|t| t.kind == Highlight::Builtin).map(slice).collect();
        assert!(builtins.contains(&"format"), "{builtins:?}");
        assert!(builtins.contains(&"floor"), "{builtins:?}");
    }

    #[test]
    fn multibyte_text_does_not_panic() {
        let text = "local 中文 = \"你好😀\" -- 注释烫\nprint(中文)";
        let tokens = lex(text);
        assert!(!tokens.is_empty());
        for t in &tokens {
            assert!(text.get(t.range.clone()).is_some(), "{t:?}");
        }
    }

    #[test]
    fn blocks_handle_for_and_while_do() {
        // The `do` after for/while belongs to the loop, not a standalone block.
        let text = "for i = 1, 10 do\n    if i > 5 then\n        print(i)\n    end\nend";
        let tokens = lex(text);
        let keywords = keyword_tokens(text, &tokens);
        let (closed, unclosed, stray) = scan_blocks(text, &keywords);
        assert_eq!(closed.len(), 2, "for+if closed, got {closed:?}");
        assert!(unclosed.is_empty(), "{unclosed:?}");
        assert!(stray.is_empty(), "{stray:?}");

        let text = "while x do\n    local f = function() return 1 end\nend";
        let tokens = lex(text);
        let keywords = keyword_tokens(text, &tokens);
        let (closed, unclosed, stray) = scan_blocks(text, &keywords);
        assert_eq!(closed.len(), 2, "{closed:?}");
        assert!(unclosed.is_empty() && stray.is_empty());

        // A standalone `do` block after a while header still pushes.
        let text = "while a do end\ndo print(1) end";
        let tokens = lex(text);
        let keywords = keyword_tokens(text, &tokens);
        let (closed, unclosed, stray) = scan_blocks(text, &keywords);
        assert_eq!(closed.len(), 2, "{closed:?}");
        assert!(unclosed.is_empty() && stray.is_empty());
    }

    #[test]
    fn structure_and_folding() {
        let text = "--[[ header\ncomment ]]\nfunction M.add(a, b)\n    return a + b\nend\nlocal function helper(x)\n    local y = x\n    return y\nend\nlocal count = 0";
        let (symbols, folds) = structure(text);
        let names: Vec<&str> = symbols.iter().map(|s| s.name.as_str()).collect();
        assert!(names.contains(&"M.add"), "{names:?}");
        assert!(names.contains(&"helper"), "{names:?}");
        assert!(names.contains(&"count"), "{names:?}");
        let add = symbols.iter().find(|s| s.name == "M.add").unwrap();
        assert_eq!(add.kind, SymbolKind::Function);
        let helper = symbols.iter().find(|s| s.name == "helper").unwrap();
        assert!(helper.parent.is_none());
        assert!(folds.iter().any(|f| f.kind == FoldKind::Comment));
        assert!(folds.iter().any(|f| f.kind == FoldKind::Region));
    }

    #[test]
    fn completion_after_dot_offers_stdlib_members() {
        let text = "math.";
        let items = completion_items(text, text.len());
        let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        assert!(labels.contains(&"floor"), "{labels:?}");
        assert!(labels.contains(&"pi"), "{labels:?}");
        let text = "string.format";
        let at = text.find("format").unwrap() + 3;
        let items = completion_items(text, at);
        assert!(items.iter().any(|i| i.label == "format"), "{items:?}");
        // Unknown table: declared names, not stdlib members.
        let text = "local player = 1\nplayer.";
        let items = completion_items(text, text.len());
        assert!(items.iter().any(|i| i.label == "player"), "{items:?}");
        assert!(!items.iter().any(|i| i.label == "floor"), "{items:?}");
    }

    #[test]
    fn completion_plain_offers_keywords_snippets_and_locals() {
        let text = "local total = 1\ntot";
        let items = completion_items(text, text.len());
        assert!(items.iter().any(|i| i.label == "total"), "{items:?}");
        let text = "fun";
        let items = completion_items(text, text.len());
        assert!(items.iter().any(|i| i.label == "function" && i.snippet), "{items:?}");
        let text = "for";
        let items = completion_items(text, text.len());
        assert!(items.iter().any(|i| i.label == "forin" && i.snippet), "{items:?}");
        let text = "lo";
        let items = completion_items(text, text.len());
        assert!(items.iter().any(|i| i.label == "local" && i.kind == Some(CompletionKind::Keyword)), "{items:?}");
        assert!(items.iter().any(|i| i.label == "local" && i.snippet), "{items:?}");
    }

    #[test]
    fn hover_documents_keywords_stdlib_and_locals() {
        let mut p = Lua;
        let text = "local x = 1\nmath.floor(1.5)\nlocal function greet(name)\n    return \"hi \" .. name\nend\ngreet(\"a\")";
        // Keyword.
        let at = position(text, text.find("local").unwrap() + 2);
        let h = p.hover(&doc(text), at).unwrap();
        assert!(h.markdown.contains("local"), "{}", h.markdown);
        // Stdlib member.
        let at = position(text, text.find("floor").unwrap() + 2);
        let h = p.hover(&doc(text), at).unwrap();
        assert!(h.markdown.contains("math.floor") && h.markdown.contains("向下取整"), "{}", h.markdown);
        // Declared function.
        let at = position(text, text.rfind("greet").unwrap() + 2);
        let h = p.hover(&doc(text), at).unwrap();
        assert!(h.markdown.contains("greet(name)"), "{}", h.markdown);
        // Parameters are not declarations: no hover.
        let at = position(text, text.find("name)").unwrap() + 1);
        assert!(p.hover(&doc(text), at).is_none());
    }

    #[test]
    fn definition_jumps_to_declarations() {
        let mut p = Lua;
        let text = "local count = 0\nlocal function tick()\n    count = count + 1\nend\ntick()";
        let at = position(text, text.rfind("tick").unwrap() + 1);
        let targets = p.definition(&doc(text), at);
        assert_eq!(targets.len(), 1);
        assert!(text[targets[0].range.start.line as usize..].len() > 0);
        let decl_line = text.lines().nth(targets[0].range.start.line as usize).unwrap();
        assert!(decl_line.contains("function tick"), "{decl_line}");
        // `count` inside the body jumps to the local declaration.
        let at = position(text, text.find("count = count").unwrap() + 8);
        let targets = p.definition(&doc(text), at);
        assert_eq!(targets.len(), 1);
        let decl_line = text.lines().nth(targets[0].range.start.line as usize).unwrap();
        assert!(decl_line.contains("local count"), "{decl_line}");
        // Unknown name → nothing.
        let at = position(text, text.rfind("end").unwrap() + 1);
        assert!(p.definition(&doc(text), at).is_empty());
    }

    #[test]
    fn diagnostics_unclosed_and_stray_blocks() {
        let mut p = Lua;
        let text = "function f()\n    if x then\n        print(1)\nend";
        let diags = p.diagnostics(&doc(text));
        assert!(diags.iter().any(|d| d.code.as_deref() == Some("unclosed-block")), "{diags:?}");
        let text = "end\nlocal x = 1";
        let diags = p.diagnostics(&doc(text));
        assert!(diags.iter().any(|d| d.code.as_deref() == Some("stray-close")), "{diags:?}");
    }

    #[test]
    fn diagnostics_unbalanced_delimiters() {
        let mut p = Lua;
        let text = "print((1 + 2)";
        let diags = p.diagnostics(&doc(text));
        assert!(diags.iter().any(|d| d.code.as_deref() == Some("unclosed-delimiter")), "{diags:?}");
        let text = "local t = {1, 2]";
        let diags = p.diagnostics(&doc(text));
        assert!(diags.iter().any(|d| d.code.as_deref() == Some("mismatched-delimiter")), "{diags:?}");
        let text = "print(1)) -- ok )";
        let diags = p.diagnostics(&doc(text));
        assert!(diags.iter().any(|d| d.code.as_deref() == Some("stray-delimiter")), "{diags:?}");
    }

    #[test]
    fn strings_and_comments_do_not_trigger_diagnostics() {
        let mut p = Lua;
        let text = "local s = \"end ) if do then\"\n-- end ) if do then\n--[[ ]] local ok = true";
        assert!(p.diagnostics(&doc(text)).is_empty(), "{:?}", p.diagnostics(&doc(text)));
    }

    #[test]
    fn code_actions_offer_quick_fixes() {
        let mut p = Lua;
        let text = "local x = (1 + 2";
        let sel = EditorRange::new(position(text, 10), position(text, 11));
        let actions = p.code_actions(&doc(text), sel);
        assert!(!actions.is_empty(), "{actions:?}");
        assert!(actions[0].edits[0].1[0].text == ")");
        let text = "end";
        let sel = EditorRange::new(position(text, 0), position(text, 3));
        let actions = p.code_actions(&doc(text), sel);
        assert_eq!(actions.len(), 1);
        assert!(actions[0].edits[0].1[0].text.is_empty());
    }

    #[test]
    fn document_highlights_whole_words_only() {
        let mut p = Lua;
        let text = "local count = 1\ncount2 = count + counter\nprint(count)";
        let at = position(text, text.find("count = 1").unwrap() + 2);
        let highlights = p.document_highlights(&doc(text), at);
        assert_eq!(highlights.len(), 3, "{highlights:?}");
        // Keywords are skipped.
        let at = position(text, text.find("local").unwrap() + 2);
        assert!(p.document_highlights(&doc(text), at).is_empty());
    }

    #[test]
    fn selection_ranges_expand_from_word_to_block() {
        let mut p = Lua;
        let text = "local t = {\n    a = 1,\n}\nif t.a then\n    print(t.a)\nend";
        let at = position(text, text.find("a = 1").unwrap());
        let ranges = p.selection_ranges(&doc(text), at);
        assert!(ranges.len() >= 2, "{ranges:?}");
        // The table constructor `{ ... }` is the outermost range here.
        let last = ranges.last().unwrap();
        let last_text = text[offset(text, last.start).unwrap()..offset(text, last.end).unwrap()].to_string();
        assert!(last_text.starts_with('{') && last_text.contains("a = 1"), "{last_text}");
        // Inside the if block, the block range wins.
        let at = position(text, text.find("print(t.a)").unwrap());
        let ranges = p.selection_ranges(&doc(text), at);
        let last = ranges.last().unwrap();
        let last_text = text[offset(text, last.start).unwrap()..offset(text, last.end).unwrap()].to_string();
        assert!(last_text.contains("if t.a"), "{last_text}");
    }

    #[test]
    fn fuzz_random_and_multibyte_text_never_panics() {
        let mut state = 0x9E37_79B9u64;
        let fragments: &[&str] = &[
            "function f(", "end", "if x then", "for i=1,10 do", "while x do", "do", "until", "repeat",
            "then", "else", "elseif", "--", "--[[", "]]", "\"", "'", "\\\"", "\\", " ", "\n", "烫", "你好", "😀",
            "print(", ")", "local", "..", "...", "0x1f", "1.5e3", "::", "label::", "[==[", "]==]", "self",
        ];
        let mut p = Lua;
        let two_sp = |t: &str| {
            let _ = t;
            openidea_plugin::language_features::FormatOptions { tab_size: 2, insert_spaces: true }
        };
        for _ in 0..300 {
            let mut text = String::new();
            for _ in 0..20 {
                state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                let idx = (state >> 33) as usize % fragments.len();
                text.push_str(fragments[idx]);
            }
            let mut _unused = two_sp(&text);
            let _ = p.highlights("lua", &text);
            let _ = p.outline("lua", &text);
            let _ = SyntaxProvider::folding(&mut p, "lua", &text);
            let _ = p.diagnostics(&doc(&text));
            for (i, _) in text.char_indices() {
                let pos = position(&text, i);
                let _ = p.completion(&doc(&text), pos, None);
                let _ = p.hover(&doc(&text), pos);
                let _ = p.definition(&doc(&text), pos);
                let _ = p.document_highlights(&doc(&text), pos);
                let _ = p.selection_ranges(&doc(&text), pos);
            }
        }
    }
}
