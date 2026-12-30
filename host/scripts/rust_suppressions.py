"""Audit Rust lint levels, generated source, documentation and effective build inputs.

Read tracked and new non-ignored files independent of Cargo target selection.
The Rust lexer keeps macro bodies and inactive cfg branches. It does not expand
procedural macros or execute generators. Their generated artifacts need the
same checks in the build matrix. Only the checked-in site registry admits local expectations.
"""

import ast
from collections.abc import Iterator, Mapping
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys
import tomllib
from typing import NamedTuple

from owned_process import run_bounded


ROOT = Path(__file__).resolve().parents[2]
SOURCE_LIMIT = 4 * 1024 * 1024
REGISTRY = "Approved Clippy exceptions: reviewed sites only"
EXPECT_ERROR = "forbidden expect attribute (no registered Clippy exceptions for this site)"


class Finding(NamedTuple):
    """Source line, policy failure, and optional identity of an upstream attribute."""

    line: int
    message: str
    attribute: str = ""


class Token(NamedTuple):
    kind: str
    text: str
    line: int


# Consume entire literals, identifiers and nested comments before looking for
# attributes. In particular a lifetime must not eat the text up to another '.
LEXEME = re.compile(
    r"(?P<space>[\s\u200e\u200f]+)|(?P<line>//[^\n]*)|(?P<block>/\*)"
    r'|(?P<raw>(?:br|cr|r)\#*")|(?P<string>[bc]?")'
    r"|(?P<char>b?'(?:\\(?:x[0-9a-fA-F]{2}|u\{[a-fA-F0-9_]+\}|.)|[^\\'\n])')"
    r"|(?P<ident>(?:r\#)?[^\W\d]\w*)|(?P<punct>.)"
)
BLOCK_DELIMITER = re.compile(r"/\*|\*/")
STRING_END = re.compile(r'\\[\s\S]|"')
ESCAPE = re.compile(r"\\(?:u\{([a-fA-F0-9_]+)\}|x([a-fA-F0-9]{2})|\n\s*|(.))")


def unescape(match: re.Match[str]) -> str:
    """Decode Rust string escapes for literal templates and doc attributes."""
    if match[1] or match[2]:
        return chr(int((match[1] or match[2]).replace("_", ""), 16))
    if match[3] is None:
        return ""
    return {"n": "\n", "r": "\r", "t": "\t", "0": "\0"}.get(match[3], match[3])


def lex(source: str) -> Iterator[Token]:
    """Yield Rust tokens and doc comments with one-based source lines."""
    position, line = 0, 1
    while position < len(source):
        match = LEXEME.match(source, position)
        if match is None or match.lastgroup is None:
            raise ValueError(f"unrecognized Rust token at line {line}")
        kind, text, end = match.lastgroup, match[0], match.end()
        if kind == "line":
            if text.startswith("//!") or (text.startswith("///") and not text.startswith("////")):
                yield Token("doc", text[3:], line)
        elif kind == "block":
            depth = 1
            for delimiter in BLOCK_DELIMITER.finditer(source, end):
                depth += 1 if delimiter[0] == "/*" else -1
                if not depth:
                    end = delimiter.end()
                    break
            else:
                raise ValueError(f"unterminated Rust block comment at line {line}")
            block = source[position:end]
            if block.startswith("/*!") or (
                block.startswith("/**") and not block.startswith(("/***", "/**/"))
            ):
                yield Token("doc", re.sub(r"(?m)^[ \t]*\* ?", "", block[3:-2]), line)
        elif kind == "raw":
            closing = '"' + "#" * text.count("#")
            finish = source.find(closing, end)
            if finish < 0:
                raise ValueError(f"unterminated Rust raw string at line {line}")
            yield Token("literal", source[end:finish], line)
            end = finish + len(closing)
        elif kind == "string":
            for part in STRING_END.finditer(source, end):
                if part[0] == '"':
                    yield Token("literal", ESCAPE.sub(unescape, source[end : part.start()]), line)
                    end = part.end()
                    break
            else:
                raise ValueError(f"unterminated Rust string at line {line}")
        elif kind != "space":
            yield Token(kind, text.removeprefix("r#"), line)
        line += source.count("\n", position, end)
        position = end


def attributes(tokens: list[Token], words: list[str]) -> Iterator[Finding]:
    """Check all levels inside attributes, including cfg_attr and doc(test(attr(...)))."""
    levels = {"allow", "warn", "expect"}
    # Forwarding an entire #[...:meta] accepts only a source attribute, which
    # this same pass scans at the call site. A computed level is opaque.
    forwarded = {
        words[i + 3]
        for i, word in enumerate(words)
        if word == "#"
        and words[i + 1 : i + 3] == ["[", "$"]
        and words[i + 4 : i + 7] == [":", "meta", "]"]
    }
    forwarded_tokens = {
        words[i + 5]
        for i, word in enumerate(words)
        if word == "#"
        and words[i + 1 : i + 5] == ["[", "$", "(", "$"]
        and words[i + 6 : i + 11] == [":", "tt", ")", "*", "]"]
    }
    in_attribute = macro_depth = 0
    for i, word in enumerate(words):
        if word == "#" and (words[i + 1 : i + 2] == ["["] or words[i + 1 : i + 3] == ["!", "["]):
            start = i
            body = i + (3 if words[i + 1] == "!" else 2)
            in_attribute = 1
            continue
        if not in_attribute:
            # Also catch a bare meta argument passed through a macro.
            if word in {"(", "[", "{"} and (macro_depth or (i and words[i - 1] == "!")):
                macro_depth += 1
            elif word in {")", "]", "}"} and macro_depth:
                macro_depth -= 1
            if (
                macro_depth
                and word in levels
                and words[i + 1 : i + 2] == ["("]
                and (not i or words[i - 1] not in {".", ":", "fn", "$"})
            ):
                yield Finding(tokens[i].line, f"forbidden {word} meta argument")
            if word == "cfg" and words[i + 1 : i + 3] == ["!", "("]:
                depth = 1
                for j in range(i + 3, len(words)):
                    depth += int(words[j] == "(") - int(words[j] == ")")
                    if not depth:
                        break
                    if (words[j] == "clippy" and words[j + 1 : j + 2] != [":"]) or (
                        words[j - 2 : j] == ["feature", "="] and tokens[j].text == "cargo-clippy"
                    ):
                        yield Finding(tokens[j].line, "Clippy-only cfg expression")
                        break
            continue
        if i < body:
            continue
        if word == "[":
            in_attribute += 1
        elif word == "]":
            in_attribute -= 1
            if in_attribute:
                continue
            meta = words[body:i]
            signature = " ".join(words[start : i + 1])
            for n, name in enumerate(meta):
                after = meta[n + 1 : n + 2]
                message = ""
                if name in levels and (after == ["("] or n == 0):
                    message = f"forbidden {name} attribute"
                    if name == "expect":
                        message = EXPECT_ERROR
                elif meta[0] in {"cfg", "cfg_attr"} and (
                    (name == "clippy" and after != [":"])
                    or (
                        meta[n - 2 : n] == ["feature", "="]
                        and tokens[body + n].text == "cargo-clippy"
                    )
                ):
                    message = "Clippy-only cfg predicate"
                elif name == "rustfmt_skip" or meta[n : n + 4] == ["rustfmt", ":", ":", "skip"]:
                    message = "formatting skip"
                elif name == "ignore" and (n == 0 or meta[n - 1] == ","):
                    message = "ignored test"
                elif name == "hidden" and "doc" in meta[:n]:
                    message = "hidden documentation"
                elif (
                    name == "$"
                    and (n == 0 or (meta[0] == "cfg_attr" and meta[n - 1] == ","))
                    and not (
                        (len(meta) in {2, 4} and meta[1] in forwarded)
                        or (
                            len(meta) in {6, 8}
                            and meta[3] in forwarded_tokens
                            and meta[-2:] == [")", "*"]
                        )
                    )
                ):
                    message = "computed attribute name"
                if message:
                    yield Finding(tokens[body + n].line, message, signature)
    if in_attribute:
        raise ValueError(f"unterminated Rust attribute at line {tokens[start].line}")


FENCE = re.compile(r"^\s*(?:>\s*)*(`{3,}|~{3,})(.*)$")
RUST_TAG = re.compile(
    r"\b(rs|rust|compile_fail|should_panic|no_run|ignore(?:-[\w-]+)?|edition\d+|standalone_crate)\b"
)


def examples(text: str, first_line: int = 1) -> Iterator[tuple[str, str, int]]:
    """Yield source with hidden lines intact, fence info and one-based code line."""
    fence, info = "", ""
    block: list[str] = []
    start = first_line
    for line, raw in enumerate(text.splitlines(), first_line):
        marker = FENCE.match(raw)
        if fence:
            if marker and marker[1].startswith(fence) and not marker[2].strip():
                yield "\n".join(block), info, start
                fence, block = "", []
            else:
                block.append(re.sub(r"^\s*> ?", "", raw) if raw.lstrip().startswith(">") else raw)
        elif marker:
            if block:
                yield "\n".join(block), "", start
            fence, info, block, start = marker[1], marker[2].strip(), [], line + 1
        elif raw.startswith(("    ", "\t")) or (block and not raw.strip()):
            if not block:
                start = line
            block.append(raw)
        elif block:
            yield "\n".join(block), "", start
            block = []
    if fence:
        raise ValueError(f"unclosed Markdown fence at line {start - 1}")
    if block:
        yield "\n".join(block), "", start


def markdown(text: str, first_line: int = 1) -> Iterator[Finding]:
    """Check fenced and indented examples after rustdoc hidden-line processing."""
    for source, info, start in examples(text, first_line):
        yield from example(source, info, start)


def example(source: str, info: str, first_line: int) -> Iterator[Finding]:
    """Preserve diagnostics at the Markdown source line, including invisible setup."""
    if not info or RUST_TAG.search(info):
        if re.search(r"\bignore\b", info):
            yield Finding(first_line - 1, "ignored doctest")
        if not re.search(r"#|\b(?:allow|expect|warn|clippy)\b", source):
            return
        code = re.sub(r"(?m)^([ \t]*)#(?: |(?=#))", r"\1", source)
        for issue in rust(code, nested=True):
            yield issue._replace(line=first_line + issue.line - 1)
    elif info in {
        "bash",
        "sh",
        "shell",
        "powershell",
        "pwsh",
        "cmd",
        "console",
        "toml",
        "yaml",
        "yml",
    }:
        for issue in flag_findings(source):
            yield issue._replace(line=first_line + issue.line - 1)


def literal_tokens(source: str) -> Iterator[Token]:
    """Fold static concat! strings before recognizing contiguous doc attributes."""
    tokens = list(lex(source))
    i = 0
    while i < len(tokens):
        token = tokens[i]
        if (
            token.kind == "ident"
            and token.text == "concat"
            and [t.text for t in tokens[i + 1 : i + 3]] == ["!", "("]
        ):
            end = i + 3
            while end < len(tokens) and (tokens[end].kind == "literal" or tokens[end].text == ","):
                end += 1
            if end < len(tokens) and tokens[end].text == ")":
                value = "".join(t.text for t in tokens[i + 3 : end] if t.kind == "literal")
                yield Token("literal", value, token.line)
                i = end + 1
                continue
        yield token
        i += 1


def doc_tokens(source: str) -> Iterator[Token]:
    """Treat #[doc = "..."] as a doc comment, including inner attributes."""
    tokens = list(literal_tokens(source))
    i = 0
    while i < len(tokens):
        token = tokens[i]
        if token.kind == "punct" and token.text == "#" and i + 5 < len(tokens):
            body = i + (2 if tokens[i + 1].text == "!" else 1)
            if (
                body + 4 < len(tokens)
                and [t.text for t in tokens[body : body + 3]] == ["[", "doc", "="]
                and tokens[body + 3].kind == "literal"
                and tokens[body + 4].text == "]"
            ):
                yield Token("doc", tokens[body + 3].text, tokens[body + 3].line)
                i = body + 5
                continue
        yield token
        i += 1


def rust(source: str, *, generator: bool = False, nested: bool = False) -> Iterator[Finding]:
    """Inspect one Rust source or doc example, retaining emitted code in generators."""
    tokens: list[Token] = []
    docs: list[str] = []
    for token in doc_tokens(source):
        if token.kind == "doc":
            if not nested:
                if not docs:
                    doc_line = token.line
                docs.append(token.text.removeprefix(" "))
        else:
            if docs:
                yield from markdown("\n".join(docs), doc_line)
                docs = []
            tokens.append(token)
    if docs:
        yield from markdown("\n".join(docs), doc_line)
    # Mask all literal data before matching punctuation or attribute names.
    words = [token.text if token.kind != "literal" else '""' for token in tokens]
    yield from attributes(tokens, words)
    if nested:
        return
    generator |= "TokenStream" in words or (
        "write" in words and any(t.kind == "literal" and t.text.endswith(".rs") for t in tokens)
    )
    for i, token in enumerate(tokens):
        if token.kind != "literal":
            continue
        if words[max(0, i - 2) : i] == ["doc", "="]:
            yield from markdown(token.text, token.line)
        if generator or any(
            caller in {"write", "write_all", "writeln", "push_str", "format", "concat", "parse"}
            for caller in words[max(0, i - 16) : i]
        ):
            yield from template(token.text, token.line)
        for issue in flag_findings(token.text):
            yield issue._replace(line=token.line + issue.line - 1)


def template(text: str, line: int) -> Iterator[Finding]:
    """Audit literal Rust emitted by a script, build.rs, or source template."""
    if "#" in text and re.search(r"allow|expect|warn|ignore|rustfmt|clippy|hidden", text):
        for issue in rust(text, nested=True):
            yield issue._replace(line=line + issue.line - 1, message=f"generated {issue.message}")


# Restrict short attached forms to lint spellings. PowerShell's -Algorithm,
# -AssemblyName, etc. and llvm-nm's "-A --defined-only" are unrelated.
FLAG = re.compile(
    r"""(?<![\w-])(?:--(?:allow|warn|force-warn|cap-lints|exclude|skip)(?![\w-])"""
    r"""|-(?!Algorithm\b|AssemblyName\b|AllowFailure\b)[AW](?=[a-z_]|$|[\x1f\s='"\],])"""
    r"""|(?:-Z\s*)?crate-attr\s*=(?=[^\n]*\b(?:allow|warn|expect)\s*\())"""
)
OVERRIDE = re.compile(
    r"(?i)(?:RUSTC(?:_WORKSPACE)?_WRAPPER|CARGO_BUILD_RUSTC(?:_WORKSPACE)?_WRAPPER|"
    r"RUSTC_BOOTSTRAP|CLIPPY_CONF_DIR|RUSTC|RUSTDOC|CARGO_BUILD_RUSTC|CARGO_BUILD_RUSTDOC)"
)
FLAGS_ENV = re.compile(
    r"(?i)(?:(?:CARGO_(?:ENCODED|BUILD|TARGET_.+|HOST(?:_.+)?)_)?RUST(?:DOC)?FLAGS"
    r"|CARGO_ALIAS_.+|CLIPPY_ARGS|CARGO_PROFILE_.+_RUSTFLAGS)"
)


def flag_findings(text: str) -> Iterator[Finding]:
    """Recognize split, attached and unit-separator-encoded compiler flags."""
    for match in FLAG.finditer(text):
        prefix = text[: match.start()].rsplit("\n", 1)[-1]
        tail = text[match.end() :]
        if match[0] == "-W" and re.match(r"""[\s\x1f'",]+help\b""", tail):
            continue
        if match[0] == "-A" and "llvm-nm" in prefix and tail.startswith(" --defined-only"):
            continue
        yield Finding(text.count("\n", 0, match.start()) + 1, f"forbidden flag {match[0]}")


def environment(values: Mapping[str, str]) -> Iterator[str]:
    """Do not print private environment values. Report only affected keys."""
    for key, value in values.items():
        if not value:
            continue
        if FLAGS_ENV.fullmatch(key):
            if key.upper() == "CLIPPY_ARGS":
                value = value.replace("__CLIPPY_HACKERY__", "\x1f")
            for issue in flag_findings(value):
                yield f"{key}: {issue.message}"
            if re.search(r"(?:^|[\s\x1f])@", value):
                yield f"{key}: opaque compiler response file"
        elif OVERRIDE.fullmatch(key):
            yield f"{key}: external tool override"
        elif key.upper() == "CARGO_BUILD_WARNINGS" and value != "deny":
            yield f"{key}: weakened Cargo warnings"


def toml_findings(name: str, text: str) -> Iterator[Finding]:
    """Inspect parsed TOML so quoted keys, dotted keys and inline levels agree."""
    doc = tomllib.loads(text)
    if name in {"clippy.toml", ".clippy.toml"}:
        settings = {
            "check-private-items": True,
            "missing-docs-in-crate-items": False,
            "missing-docs-allow-unused": False,
        }
        for key, value in doc.items():
            if key not in settings or settings[key] is not value:
                yield Finding(1, f"unreviewed Clippy setting {key}")
    if name in {"rustfmt.toml", ".rustfmt.toml"}:
        for key in ("ignore", "skip_children", "disable_all_formatting"):
            if doc.get(key):
                yield Finding(1, f"formatting exclusion {key}")
        for key in ("unstable_features", "format_code_in_doc_comments"):
            if doc.get(key, True) is not True:
                yield Finding(1, f"disabled formatting option {key}")
        if doc.get("doc_comment_code_block_width", 0) > doc.get("max_width", 100):
            yield Finding(1, "doc_comment_code_block_width exceeds max_width")
    for prefix, section in (("", doc), ("workspace.", doc.get("workspace", {}))):
        for tool, rules in section.get("lints", {}).items():
            if tool == "workspace":
                if rules is not True:
                    yield Finding(1, "disabled workspace lint inheritance")
                continue
            for lint, rule in rules.items():
                level = rule.get("level") if isinstance(rule, dict) else rule
                if level not in {"deny", "forbid"}:
                    yield Finding(1, f"{prefix}lints.{tool}.{lint}: invalid level {level!r}")
    for key, raw in doc.get("env", {}).items():
        value = raw.get("value", "") if isinstance(raw, dict) else raw
        for reason in environment({key: str(value)}):
            yield Finding(1, reason)
    build = doc.get("build", {})
    if isinstance(build, dict):
        if build.get("warnings", "deny") != "deny":
            yield Finding(1, "weakened build.warnings")
        for key in ("rustc", "rustdoc", "rustc-wrapper", "rustc-workspace-wrapper"):
            if build.get(key):
                yield Finding(1, f"build.{key}: external tool override")
    if name in {"config.toml", "config"} and "include" in doc:
        yield Finding(1, "unreviewed Cargo config include")

    def values(node: object) -> Iterator[str]:
        if isinstance(node, dict):
            for child in node.values():
                yield from values(child)
        elif isinstance(node, list):
            for child in node:
                yield from values(child)
        elif isinstance(node, str):
            yield node

    for value in values(doc):
        yield from flag_findings(value)
    if name in {"config.toml", "config"}:
        for line, row in enumerate(text.splitlines(), 1):
            if re.search(r"""['"]@[^'"]+['"]""", row) and not row.strip().startswith("#"):
                yield Finding(line, "opaque compiler response file")


def literal(node: ast.AST) -> str:
    """Recover static fragments of Python string and command expressions."""
    if isinstance(node, ast.Constant):
        if isinstance(node.value, bytes):
            return node.value.decode("utf-8", "replace")
        if isinstance(node.value, str):
            return node.value
    elif isinstance(node, ast.BinOp) and isinstance(node.op, ast.Add):
        return literal(node.left) + literal(node.right)
    elif isinstance(node, ast.JoinedStr):
        return "".join(literal(value) for value in node.values)
    return ""


def python_findings(text: str) -> Iterator[Finding]:
    """Check Python commands, environment assignments and source-emitting calls."""
    nodes = list(ast.walk(ast.parse(text)))
    writers = {"write", "writelines", "write_text", "write_bytes", "print"}
    # A dictionary may describe a capture or hold input for a rejection test.
    # Restrict tool overrides to process environments and actual mutations.
    environments: set[ast.AST] = set()
    for call in nodes:
        if not isinstance(call, ast.Call):
            continue
        environments.update(kw.value for kw in call.keywords if kw.arg == "env")
        if (
            isinstance(call.func, ast.Attribute)
            and call.func.attr == "update"
            and isinstance(call.func.value, ast.Attribute)
            and call.func.value.attr == "environ"
        ):
            environments.update(call.args)
    names = {node.id for node in environments if isinstance(node, ast.Name)}
    for assignment in nodes:
        if isinstance(assignment, ast.Assign) and any(
            isinstance(target, ast.Name) and target.id in names for target in assignment.targets
        ):
            environments.add(assignment.value)
    for node in nodes:
        if isinstance(node, (ast.List, ast.Tuple, ast.Set, ast.Dict)):
            children = node.values if isinstance(node, ast.Dict) else node.elts
            for index, child in enumerate(children):
                if (
                    literal(child) == "-W"
                    and index + 1 < len(children)
                    and literal(children[index + 1]) == "help"
                ):
                    continue
                for issue in flag_findings(literal(child)):
                    yield issue._replace(line=child.lineno + issue.line - 1)
            if isinstance(node, ast.Dict) and node in environments:
                for field, child in zip(node.keys, node.values, strict=True):
                    if field is not None and OVERRIDE.fullmatch(literal(field)) and literal(child):
                        yield Finding(child.lineno, "external tool override")
        if isinstance(node, (ast.Assign, ast.AnnAssign, ast.AugAssign, ast.keyword)):
            if node.value is not None:
                value = literal(node.value)
                for issue in flag_findings(value):
                    yield issue._replace(line=node.lineno + issue.line - 1)
                yield from template(value, node.lineno)
                if isinstance(node, ast.keyword):
                    keys = [node.arg or ""]
                else:
                    targets = node.targets if isinstance(node, ast.Assign) else [node.target]
                    keys = [
                        literal(target.slice)
                        for target in targets
                        if isinstance(target, ast.Subscript)
                    ]
                for key in keys:
                    if OVERRIDE.fullmatch(key) and value:
                        yield Finding(node.lineno, "external tool override")
        if isinstance(node, ast.Call):
            called = node.func
            if isinstance(called, ast.Attribute):
                name = called.attr
            elif isinstance(called, ast.Name):
                name = called.id
            else:
                continue
            if (
                name == "putenv"
                and len(node.args) == 2
                and OVERRIDE.fullmatch(literal(node.args[0]))
            ):
                yield Finding(node.lineno, "external tool override")
            if name in writers | {
                "run",
                "run_bounded",
                "system",
                "Popen",
                "append",
                "extend",
                "putenv",
            }:
                for argument in node.args:
                    value = literal(argument)
                    for issue in flag_findings(value):
                        yield issue._replace(line=argument.lineno + issue.line - 1)
                    if name in writers:
                        yield from template(value, argument.lineno)


def script_findings(text: str) -> Iterator[Finding]:
    """Check workflow commands, shell wrappers and literal Rust source here-docs."""
    for match in re.finditer(r"#\s*!?\s*\[", text):
        # A quoted shell argument may end immediately after the attribute.
        # Stop exactly at the matching delimiter instead of lexing shell syntax.
        depth = 0
        words: list[str] = []
        tokens: list[Token] = []
        for token in lex(text[match.start() :]):
            tokens.append(token)
            word = token.text if token.kind != "literal" else '""'
            words.append(word)
            depth += int(word == "[") - int(word == "]")
            if word == "]" and depth == 0:
                for issue in attributes(tokens, words):
                    yield issue._replace(
                        line=text.count("\n", 0, match.start()) + issue.line,
                        message=f"generated {issue.message}",
                    )
                break
    text = re.sub(r"[\\`^]\r?\n", "", text)
    for line, raw in enumerate(text.splitlines(), 1):
        if raw.lstrip().startswith("#"):
            continue
        command = re.split(r"\s+#(?:\s|$)", raw, maxsplit=1)[0].replace("''", "").replace('""', "")
        for issue in flag_findings(command):
            yield issue._replace(line=line)
        if re.search(
            r"""(?:build\.warnings\s*=|CARGO_BUILD_WARNINGS\s*[:=])\s*["']?(?:warn|allow)\b""",
            command,
        ):
            yield Finding(line, "weakened build.warnings")
        if re.search(
            r"\b(?:RUSTC_BOOTSTRAP|RUSTC_(?:WORKSPACE_)?WRAPPER|CLIPPY_CONF_DIR)\s*[:=]", raw
        ):
            yield Finding(line, "unreviewed tool override")


def inspect(path: Path, text: str) -> Iterator[Finding]:
    """Dispatch an input without compiling, importing or executing it."""
    name = path.name.lower()
    if path.name == "LINT_POLICY.md":
        if (
            text.splitlines().count(REGISTRY) != 1
            or len(re.findall(r"(?i)Approved Clippy exceptions", text)) != 1
        ):
            yield Finding(1, "expected exactly one reviewed exception registry")
        for line, row in enumerate(text.splitlines(), 1):
            if re.search(r"\bCLIPPY-FP\b", row, re.IGNORECASE):
                yield Finding(line, "stale Clippy exception record")
    if name.endswith((".rs", ".inc")) or ".rs." in name:
        yield from rust(text, generator=name in {"build.rs", "build_support.rs"})
    elif name.endswith((".md", ".markdown", ".mdx")):
        yield from markdown(text)
    elif name.endswith(".py"):
        yield from python_findings(text)
    elif name.endswith(".toml") or name == "config":
        yield from toml_findings(name, text)
    else:
        yield from script_findings(text)


SOURCE_SUFFIXES = (
    ".rs",
    ".toml",
    ".toml.orig",
    ".md",
    ".mdx",
    ".markdown",
    ".py",
    ".ps1",
    ".psm1",
    ".yml",
    ".yaml",
    ".sh",
    ".bash",
    ".zsh",
    ".fish",
    ".cmd",
    ".bat",
    ".in",
    ".txt",
    ".tmpl",
    ".template",
    ".jinja",
    ".jinja2",
    ".j2",
    ".hbs",
    ".tera",
    ".inc",
    ".env",
    ".mk",
    ".cmake",
    ".js",
    ".cjs",
    ".mjs",
    ".ts",
    ".code-workspace",
)


def inventory(root: Path, listing: bytes) -> set[Path]:
    """Validate NUL-delimited Git output and reject missing or escaping inputs."""
    if not listing or not listing.endswith(b"\0") or len(listing) > 8 * 1024 * 1024:
        raise ValueError("invalid or oversized suppression inventory")
    names = listing[:-1].decode("utf-8").split("\0")
    if len(names) > 65536:
        raise ValueError("suppression inventory exceeds 65536 paths")
    selected: set[Path] = set()
    for name in names:
        relative = PurePosixPath(name)
        if (
            not name
            or relative.is_absolute()
            or relative.as_posix() != name
            or ".." in relative.parts
            or "\\" in name
            or ":" in name
            or any(ord(char) < 32 for char in name)
        ):
            raise ValueError(f"invalid source path {name!r}")
        if (
            not relative.suffix
            or relative.name.lower().endswith(SOURCE_SUFFIXES)
            or relative.name in {"settings.json", "tasks.json", "package.json"}
        ):
            path = root.joinpath(*relative.parts)
            if not path.is_file() or path.is_symlink() or not path.resolve().is_relative_to(root):
                raise ValueError(f"source is missing or outside the repository: {name!r}")
            selected.add(path)
    if not any(path.suffix == ".rs" for path in selected) or root / "Cargo.toml" not in selected:
        raise ValueError("missing Rust or Cargo inventory")
    return selected


def inherited(root: Path, files: set[Path]) -> set[Path]:
    """Include both Cargo config spellings at all package and ancestor levels."""
    ancestors = {root, *root.parents}
    for path in files:
        if path.name == "Cargo.toml":
            ancestors.update(path.parents)
    home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")).resolve()
    configs = {directory / ".cargo" for directory in ancestors} | {home}
    candidates = {folder / name for folder in configs for name in ("config.toml", "config")}
    for directory in ancestors:
        for name in ("clippy.toml", ".clippy.toml", "rustfmt.toml", ".rustfmt.toml"):
            candidates.add(directory / name)
    return {path for path in candidates if path.is_file()}


# Bind full path and content of every finding-bearing upstream input. Derived
# after comparison with the SHA-256 verified archives in firmware/vendor's
# provenance records. The three Trouble serial tests additionally retain the
# reviewed guard requiring physical Zephyr adapters. No vendor subtree is
# skipped. Any changed or new finding-bearing file fails until independently
# compared with the relevant archive again.
VENDOR_DIGESTS = {
    "bt-hci": "d3b2efd43d81ba6513f7a3be789448082054ffc1dff65ddf5f3c44d0c4562982",
    "cyw43": "f553decefc6ed5300c2d8bc26f7cc557684fd220eb4d02121eede16439cff573",
    "embassy-rp": "d53f31012c3ffd5c86ed2e2e34ae3f2f7dd7bb3ffdc71a02ab009918dabdd769",
    "trouble-host": "c19594f6465cc6237932ab0a4b80aee8922ba3d78a764c1ab6e7745d885a5a1f",
}


# Only registered Rust attributes with exact owner, reason and source shape may
# discharge a finding. Rustc/Clippy still diagnose unfulfilled expectations.
_SITE = re.compile(
    r"(?m)^[ \t]*// CLIPPY-LOCAL ([A-Z][0-9]{3}) (?:—|-) ([^\n]{12,})\n"
    r"[ \t]*#\[(?:cfg_attr\(\s*(filter_(?:pico2|ngm_identity|ngm_collector|ble_probe)_(?:info|warn|error)),\s*)?"
    r"expect\(\s*clippy::(\w+),\s*reason\s*=\s*\"([^\"\n]{12,})\"\s*,?\s*\)\s*(?(3)\))\]"
)
_ENTRY = re.compile(
    r"^\| ([A-Z][0-9]{3}) \| \x60([\w./-]+\.rs)\x60 \| \x60(\w+)\x60 \| ([0-9a-f]{64}) \|$"
)
_ENTRY_PREFIX = re.compile(r"^\| [A-Z][0-9]{3} \|")


def site_entries(name: str, text: str) -> Iterator[tuple[int, str]]:
    """Bind the marker, reason and scope to one exact reviewed source file."""
    # Hashing the complete file prevents widening a wrapper, adding a second
    # diagnostic inside it, or changing the cfg while keeping an old reason.
    text = text.replace("\r\n", "\n")
    checksum = hashlib.sha256(text.encode()).hexdigest()
    if text.count("CLIPPY-LOCAL") != len(_SITE.findall(text)):
        raise ValueError(f"{name}: malformed or orphaned Clippy review marker")
    for match in _SITE.finditer(text):
        ident, rationale, gate, lint, reason = match.groups()
        if any(len(part.strip()) < 12 for part in (rationale, reason)):
            raise ValueError(f"{ident}: missing Clippy rationale or reason")
        if bool(gate) != (lint == "missing_asserts_for_indexing"):
            raise ValueError(f"{ident}: only level-specific defmt blocks are conditional")
        start = text.index("#[", match.end(2), match.end())
        offset = text.index("expect(", start, match.end())
        yield (
            text.count("\n", 0, offset) + 1,
            f"| {ident} | {chr(96)}{name}{chr(96)} | {chr(96)}{lint}{chr(96)} | {checksum} |",
        )


def approvals(root: Path) -> dict[str, str]:
    """Admit only reviewed exact lint names under the frozen nursery/restriction policy."""
    entries: dict[str, str] = {}
    rules = json.loads(
        (root / "docs/validation/rust-lint-inventory.json").read_text(encoding="utf-8")
    )["tools"]["clippy"]
    for row in (root / "LINT_POLICY.md").read_text(encoding="utf-8").splitlines():
        if not _ENTRY_PREFIX.match(row):
            continue
        match = _ENTRY.fullmatch(row)
        if not match:
            raise ValueError("malformed Clippy review row")
        ident, path, lint, _ = match.groups()
        rule = rules.get(lint)
        if (
            ident in entries
            or not rule
            or rule["level"] != "deny"
            or rule["groups"] not in (["nursery"], ["restriction"])
            or not path.startswith(
                ("firmware/ble-probe/src/", "firmware/pico2/src/", "configurator/src/")
            )
            or ".." in path.split("/")
        ):
            raise ValueError(f"{ident}: unexpected Clippy review scope")
        entries[ident] = row
    if not entries:
        raise ValueError("missing reviewed Clippy sites")
    return entries


def review_sites(
    name: str, text: str, issues: list[Finding], remaining: dict[str, str]
) -> list[Finding]:
    """Consume each registered source site exactly once, preserving unrelated diagnostics."""
    for line, entry in site_entries(name, text):
        ident = entry.split(" | ")[0].removeprefix("| ")
        if remaining.get(ident) != entry:
            raise ValueError(f"{ident}: unreviewed expectation or changed owner")
        hits = [issue for issue in issues if issue.line == line and issue.message == EXPECT_ERROR]
        if len(hits) != 1:
            raise ValueError(f"{ident}: missing or ambiguous expectation")
        issues.remove(hits[0])
        del remaining[ident]
    return issues


def check_files(
    root: Path, files: set[Path], reviewed: dict[str, str] | None = None
) -> Iterator[str]:
    """Report each site, including every candidate when a vendor digest changes."""
    if root / "LINT_POLICY.md" not in files:
        yield "LINT_POLICY.md: missing exception registry"
    remaining = dict(reviewed or {})
    records: dict[str, list[str]] = {}
    hashes = {crate: hashlib.sha256() for crate in VENDOR_DIGESTS}
    for path in sorted(files, key=lambda p: p.as_posix()):
        internal = path.is_relative_to(root)
        name = path.relative_to(root).as_posix() if internal else f"inherited {path.name}"
        try:
            with path.open("rb") as stream:
                data = stream.read(SOURCE_LIMIT + 1)
            if len(data) > SOURCE_LIMIT:
                raise ValueError("source exceeds 4 MiB")
            text = data.decode("utf-8-sig").replace("\r\n", "\n")
            issues = list(inspect(path, text))
            if internal and name.endswith(".rs") and "CLIPPY-LOCAL" in text:
                issues = review_sites(name, text, issues, remaining)
        except (OSError, ValueError, SyntaxError, AttributeError, TypeError) as error:
            yield f"{name}: audit failed: {error if internal else type(error).__name__}"
            continue
        if not issues:
            continue
        entries = [f"{name}:{issue.line}: {issue.message}" for issue in issues]
        parts = name.split("/")
        if len(parts) >= 4 and parts[:2] == ["firmware", "vendor"] and parts[2] in hashes:
            crate = parts[2]
            hashes[crate].update(name.encode() + b"\0" + hashlib.sha256(text.encode()).digest())
            records.setdefault(crate, []).extend(entries)
        else:
            yield from entries
    for ident in sorted(remaining):
        yield f"{ident}: stale registered Clippy expectation"
    for crate, expected in VENDOR_DIGESTS.items():
        if hashes[crate].hexdigest() != expected and (root / "firmware/vendor" / crate).exists():
            yield f"firmware/vendor/{crate}: upstream attribute evidence changed"
            yield from records.get(crate, [])


def audit(root: Path) -> list[str]:
    """Check all visible source and inherited controls or fail on incomplete input."""
    root = root.resolve(strict=True)
    result = run_bounded(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
        cwd=root,
        timeout=30,
        stdout_limit=8 * 1024 * 1024,
        stderr_limit=65536,
    )
    if result.returncode:
        raise ValueError("cannot enumerate suppression audit inputs")
    files = inventory(root, result.stdout)
    return [
        *environment(os.environ),
        *check_files(root, files | inherited(root, files), approvals(root)),
    ]


def main() -> int:
    """Return nonzero on any suppression or failure to inspect the repository."""
    errors = audit(ROOT)
    for error in errors:
        print(error, file=sys.stderr)
    if errors:
        return 1
    print(f"Rust suppression audit passed. Reviewed sites: {len(approvals(ROOT))}")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (ValueError, OSError, RuntimeError, subprocess.SubprocessError) as failure:
        print(f"Rust suppression audit failed: {failure}", file=sys.stderr)
        raise SystemExit(1) from failure
