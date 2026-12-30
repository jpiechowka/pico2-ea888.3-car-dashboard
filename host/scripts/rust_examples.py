"""Reconcile one expanded Rust API with its displayed and executed examples.

Run from the target workspace with --package, --target and a Cargo target
selector. rust_matrix.py supplies the configuration matrix, isolated target
directories and test receipts. --markdown checks external snippets against
that run's successful reports. --baseline-report compares the exact selected
configuration with a trusted prior run. Structural checks complement source
inventory and review of rendered pages, behavior and boundary conditions.
"""

import argparse
from collections import Counter, defaultdict
from collections.abc import Iterable, Iterator, Mapping, Sequence
from dataclasses import dataclass
import gzip
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import tomllib

from owned_process import run_bounded
from rust_suppressions import FENCE, RUST_TAG, examples, lex, rust


sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "firmware/scripts"))
from script_values import array_items, integer_value, object_fields, string_value

ROOT = Path(__file__).resolve().parents[2]
PIN = "nightly-2026-12-27"
COMMIT = "087137af9877bea8fb2762d1d50d3930e220acb5"
ARM = "thumbv8m.main-none-eabihf"
MAX_BYTES = 64 * 1024 * 1024
Record = dict[str, object]
# The Cargo group also enables the retired duplicate-version check.
CARGO_CHECKS = (
    "cargo_common_metadata",
    "negative_feature_names",
    "redundant_feature_names",
    "wildcard_dependencies",
)
# Keep each gate next to its lint. The pinned compiler diagnoses unused
# features if the corresponding deny is absent from the actual invocation.
GATES = {
    "strict_provenance_lints": ("implicit_provenance_casts",),
    "multiple_supertrait_upcastable": ("multiple_supertrait_upcastable",),
    "must_not_suspend": ("must_not_suspend",),
    "non_exhaustive_omitted_patterns_lint": ("non_exhaustive_omitted_patterns",),
    "supertrait_item_shadowing": (
        "shadowing_supertrait_items",
        "resolving_to_items_shadowing_supertrait_items",
    ),
    "marked_unchecked_type_aliases": ("unmarked_unchecked_type_aliases",),
    "unqualified_local_imports": ("unqualified_local_imports",),
}
BEHAVIORS = {
    "function",
    "macro",
    "proc_macro",
    "struct",
    "enum",
    "union",
    "trait",
    "trait_alias",
    "type_alias",
}


def digest(text: str) -> str:
    """Bind the normalized documentation or snippet to its test evidence."""
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


@dataclass(frozen=True)
class Contract:
    """One local definition, including generated APIs and re-export aliases."""

    name: str
    kind: str
    location: str
    docs: str
    public: bool
    aliases: tuple[str, ...] = ()
    fallible: str = ""
    owner: tuple[str, ...] = ()
    module: tuple[str, ...] | None = None


@dataclass(frozen=True)
class Block:
    """Preserve both views of the same rustdoc block, including escaped hashes."""

    source: str
    info: str
    line: int
    example: bool

    def lines(self, *, display: bool) -> Iterator[str]:
        for line in self.source.split("\n"):
            stripped = line.strip()
            if stripped.startswith("##"):
                yield line.replace("##", "#", 1)
            elif stripped == "#" or stripped.startswith("# "):
                if not display:
                    yield stripped[2:]
            else:
                yield line

    @property
    def compiled(self) -> str:
        return "\n".join(self.lines(display=False))

    @property
    def displayed(self) -> str:
        return "\n".join(self.lines(display=True))


def blocks(docs: str, *, external: bool = False) -> list[Block]:
    """Associate Rust snippets with their enclosing level-one heading."""
    lines = docs.splitlines()
    result: list[Block] = []
    heading = ""
    previous = 0
    for source, info, line in examples(docs):
        for before in lines[previous : line - 1]:
            if match := re.fullmatch(r" {0,3}#\s+(.+?)(?:\s+#+)?\s*", before):
                heading = match[1]
        previous = line - 1 + len(source.split("\n"))
        fenced = line >= 2 and FENCE.match(lines[line - 2]) is not None
        if info and not RUST_TAG.search(info):
            if re.search(r"(?m)^\s*(?:\w+::)*assert(?:_eq|_ne)?!\s*[\[({]", source):
                raise ValueError(f"Rust assertion in a non-Rust {info!r} fence at line {line}")
            continue
        if not fenced:
            source = "\n".join(re.sub(r"^(?: {4}|\t)", "", row) for row in source.splitlines())
        if (
            external
            and not info
            and not re.search(
                r"\b(?:fn|let|pub|struct|impl|enum|trait|mod|mut|use)\s+\w|\w+::\w+|\bassert\w*!",
                source,
            )
        ):
            continue
        result.append(Block(source, info, line, heading == "Examples" and fenced))
    return result


def words(source: str) -> list[str]:
    """Keep literal values distinguishable without treating their contents as Rust."""
    return [
        json.dumps(t.text) if t.kind == "literal" else t.text
        for t in lex(source)
        if t.kind != "doc"
    ]


def arguments(tokens: list[str]) -> Iterator[list[str]]:
    """Split macro arguments without treating nested expressions as siblings."""
    depth, start = 0, 0
    for i, token in enumerate(tokens):
        if token in {"(", "[", "{"}:
            depth += 1
        elif token in {")", "]", "}"}:
            if depth == 0:
                if i > start:
                    yield tokens[start:i]
                return
            depth -= 1
        elif token == "," and not depth:
            yield tokens[start:i]
            start = i + 1
    raise ValueError("unterminated assertion")


def normalized(expression: list[str]) -> list[str]:
    """Strip redundant outer parentheses and trailing additive identities."""
    while expression:
        if expression[-2:] in (["+", "0"], ["-", "0"], ["*", "1"], ["/", "1"]):
            expression = expression[:-2]
        elif expression[0] == "(" and expression[-1] == ")":
            depth = 0
            for value in expression[:-1]:
                depth += int(value == "(") - int(value == ")")
                if not depth:
                    return expression
            expression = expression[1:-1]
        else:
            break
    return expression


def vacuous(expression: list[str]) -> bool:
    """Reject literal short circuits and self-comparisons before accepting evidence."""
    expression = normalized(expression)
    if expression in (["true"], ["false"]):
        return True
    for pos in range(len(expression) - 1):
        pair = expression[pos : pos + 2]
        if pair not in (["|", "|"], ["&", "&"], ["=", "="], ["!", "="], ["<", "="], [">", "="]):
            continue
        left, right = normalized(expression[:pos]), normalized(expression[pos + 2 :])
        if pair == ["|", "|"]:
            if ["true"] in (left, right) or left == ["!", *right] or right == ["!", *left]:
                return True
        elif pair == ["&", "&"]:
            if ["false"] in (left, right):
                return True
        elif left == right:
            return True
    return False


def observations(tokens: list[str], observed: set[str]) -> Iterator[list[str]]:
    """Require a visible, non-reflexive assertion tied to an API use."""
    for i, token in enumerate(tokens):
        if token not in {"assert", "assert_eq", "assert_ne"} or tokens[i + 1 : i + 2] != ["!"]:
            continue
        args = list(arguments(tokens[i + 3 :]))
        if token == "assert":
            if not args or vacuous(args[0]):
                continue
            expression = args[0]
        else:
            if (
                len(args) < 2
                or normalized(args[0]) == normalized(args[1])
                or any(len(side) > 1 and vacuous(side) for side in args[:2])
            ):
                continue
            expression = args[0] + args[1]
        if observed.intersection(expression):
            yield expression


def receiver_matches(prefix: list[str], owners: set[str], bindings: set[str]) -> bool:
    """Bind the immediately preceding type, enum variant, constructor or local receiver."""
    if not prefix:
        return False
    if prefix[-2:] == [":", ":"]:
        prefix = prefix[:-2]
        if prefix and prefix[-1] == ">":
            depth = 1
            for pos in range(len(prefix) - 2, -1, -1):
                depth += int(prefix[pos] == ">") - int(prefix[pos] == "<")
                if not depth:
                    prefix = prefix[:pos]
                    if prefix[-2:] == [":", ":"]:
                        prefix = prefix[:-2]
                    break
        return bool(prefix and prefix[-1] in owners)
    if prefix[-1] != ".":
        return False
    value = prefix[:-1]
    if value and value[-1] == ")":
        depth = 1
        for pos in range(len(value) - 2, -1, -1):
            depth += int(value[pos] == ")") - int(value[pos] == "(")
            if not depth:
                value = value[:pos]
                break
    if not value:
        return False
    return value[-1] in owners | bindings or (
        len(value) >= 4 and value[-3:-1] == [":", ":"] and value[-4] in owners
    )


def assignment(stmt: list[str]) -> tuple[set[str], list[str], list[str]] | None:
    """Split a binding or write, excluding comparisons and closure arrows."""
    for i, word in enumerate(stmt):
        if (
            word != "="
            or i == 0
            or stmt[i - 1] in {"=", "!", "<"}
            or (
                stmt[i - 1] == ">"
                and not ("let" in stmt[:i] and ":" in stmt[:i] and "<" in stmt[:i])
            )
            or stmt[i + 1 : i + 2] in (["="], [">"])
        ):
            continue
        lhs = stmt[stmt.index("let") + 1 : i] if "let" in stmt[:i] else stmt[:i]
        annotation: list[str] = []
        if ":" in lhs:
            annotation = lhs[lhs.index(":") + 1 :]
            lhs = lhs[: lhs.index(":")]
        names = {v for v in lhs if v.isidentifier() and v not in {"mut", "ref", "_"}}
        return names, annotation, stmt[i + 1 :]
    return None


def statements(code: list[str]) -> Iterator[list[str]]:
    """A repeat count inside an array is not a statement boundary."""
    depth, start = 0, 0
    for i, word in enumerate(code):
        depth += int(word in {"[", "("}) - int(word in {"]", ")"})
        if (word == ";" and not depth) or i + 1 == len(code):
            yield code[start : i + 1]
            start = i + 1


def inspect_example(
    item: Contract, block: Block, crate: str, *, boundary: bool = False
) -> list[str]:
    """Check observable syntax. Semantic relevance still requires human review."""
    code = words(block.compiled)
    if crate not in code:
        return [f"example does not reference {crate}"]
    if any(
        code[i : i + 2] in (["if", "false"], ["cfg", "("], ["cfg_attr", "("])
        or (word == "fn" and code[i + 1 : i + 2] == [item.name])
        for i, word in enumerate(code)
    ) or any(
        word in {"todo", "unimplemented", "unreachable", "macro_rules"}
        and code[i + 1 : i + 2] == ["!"]
        for i, word in enumerate(code)
    ):
        return ["example contains a placeholder, disabled block or local assertion substitute"]
    # Hidden setup can bind a receiver or overwrite a variable. It cannot
    # supply the API observation or the assertion that the reader must see.
    hidden_rows = {
        i
        for i, line in enumerate(block.source.splitlines(), 1)
        if line.strip() == "#" or line.strip().startswith("# ")
    }
    displayed = [t.line not in hidden_rows for t in lex(block.compiled) if t.kind != "doc"]
    names = {item.name, *item.aliases}
    if item.kind == "module":
        names.add(crate)
        # A visible workflow may use a type imported by a hidden setup line.
        for i, token in enumerate(code):
            if token == "use" and ";" in code[i:]:
                path = code[i : code.index(";", i)]
                if crate in path:
                    names.update(t for t in path[1:] if t.isidentifier())
    observed: set[str] = set()
    owners = set(item.owner)
    receivers: set[str] = set()
    offset = 0
    for stmt in statements(code):
        shown = displayed[offset : offset + len(stmt)]
        offset += len(stmt)
        if stmt[0] == "use":
            continue
        local = set(observed)
        for j, candidate in enumerate(stmt):
            if not shown[j] or candidate not in names:
                continue
            following = stmt[j + 1 : j + 2]
            if (
                item.kind == "function"
                and following != ["("]
                and stmt[j + 1 : j + 4] != [":", ":", "<"]
            ):
                continue
            if item.kind in {"macro", "proc_macro"} and following != ["!"]:
                continue
            if owners and not receiver_matches(stmt[:j], owners, receivers):
                continue
            local.add(candidate)
            if j >= 2 and stmt[j - 1] == "." and stmt[j - 2].isidentifier():
                observed.add(stmt[j - 2])
        if binding := assignment(stmt):
            assigned, annotation, value = binding
            if any(shown) and (names.intersection(annotation) or local.intersection(value)):
                observed.update(assigned)
            else:
                observed.difference_update(assigned)
            root = value[
                : next((i for i, t in enumerate(value) if t in {"(", "{", "."}), len(value))
            ]
            if owners.intersection(annotation) or (owners | receivers).intersection(root):
                receivers.update(assigned)
            else:
                receivers.difference_update(assigned)
        visible = [word for word, include in zip(stmt, shown, strict=True) if include]
        for expression in observations(visible, local):
            markers = {"Err", "is_err"} if item.fallible == "Result" else {"None", "is_none"}
            if not boundary or markers.intersection(expression):
                return []
    return [f"missing visible use and nontrivial assertion for {item.name}"]


def linked_test(docs: str, executed: Sequence[str]) -> str | None:
    """Resolve a Markdown test reference to exactly one successful test."""
    for match in re.finditer(r"\[\x60?([\w:]+)\x60?\](?:\([^)]*\))?", docs):
        name = match[1]
        if not re.search(r"\w+\s+\w+.*\w+.*\w+", docs[: match.start()], re.DOTALL):
            continue
        matches = [t for t in executed if t == name or t.endswith("::" + name)]
        if len(matches) == 1:
            return matches[0]
    return None


def results(
    expected: Sequence[str], events: Iterable[Mapping[str, object]], *, discovery: bool
) -> set[str]:
    """Reconcile every libtest suite, name, start and terminal event."""
    pending: set[str] = set()
    finished: set[str] = set()
    active = False
    count = 0
    suites = 0
    for event in events:
        kind, state = event["type"], event["event"] if event["type"] != "report" else ""
        if kind == "report" and not active:
            continue
        if kind == "suite" and state == ("discovery" if discovery else "started") and not active:
            active = True
            count = 0 if discovery else integer_value(event["test_count"], "missing test count")
            completed = 0
        elif kind == "suite" and state == ("completed" if discovery else "ok") and active:
            if discovery:
                valid = event["tests"] == event["total"] == completed and event["benchmarks"] == 0
            else:
                valid = event["passed"] == completed == count and all(
                    event[k] == 0 for k in ("filtered_out", "failed", "measured")
                )
            if not valid or event["ignored"] != 0 or pending:
                raise ValueError(f"incomplete, skipped or filtered doctest suite: {event}")
            active = False
            suites += 1
        elif kind == "test" and active:
            name = string_value(event["name"], "missing test name")
            if name in finished:
                raise ValueError(f"duplicate doctest result: {name}")
            if discovery and state == "discovered" and event["ignore"] is False:
                finished.add(name)
                completed += 1
            elif not discovery and state == "started" and name not in pending:
                pending.add(name)
            elif not discovery and state == "ok" and name in pending:
                pending.remove(name)
                finished.add(name)
                completed += 1
            else:
                raise ValueError(f"ignored, failed or unexpected doctest event: {event}")
        else:
            raise ValueError(f"unrecognized doctest event: {event}")
    if active or not suites or not finished or Counter(expected) != Counter(finished):
        raise ValueError(
            f"missing or extra doctests: expected {len(expected)}, saw {len(finished)}, "
            f"difference {sorted(set(expected) ^ finished)[:8]}"
        )
    return finished


def contracts(data: Record, crate: str, target: str, *, library: bool) -> list[Contract]:
    """Follow local exports, trait declarations and inherent impls on the active target."""
    if data["format_version"] != 61 or data["includes_private"] is not True:
        raise ValueError("unexpected rustdoc JSON schema or missing private items")
    if object_fields(data["target"], "missing target")["triple"] != target:
        raise ValueError("rustdoc target mismatch")
    root = integer_value(data["root"], "missing root")
    index: dict[int, Record] = {}
    kinds: dict[int, str] = {}
    inner: dict[int, Record] = {}
    for key, raw in object_fields(data["index"], "missing rustdoc index").items():
        entry = object_fields(raw, "invalid item")
        if entry["crate_id"] != 0:
            continue
        ident = int(key)
        if entry["id"] != ident:
            raise ValueError("inconsistent rustdoc item identity")
        index[ident] = entry
        ((kind, body),) = object_fields(entry["inner"], "missing rustdoc definition").items()
        kinds[ident] = kind
        inner[ident] = object_fields(body, "invalid item data") if isinstance(body, dict) else {}
    if kinds[root] != "module" or index[root]["name"] != crate or not inner[root]["is_crate"]:
        raise ValueError("wrong rustdoc root crate")

    def children(parent: int) -> Iterator[int]:
        for value in array_items(inner[parent]["items"], "missing child item list"):
            yield integer_value(value, "invalid rustdoc child")

    # Rustdoc's canonical paths follow public re-exports. Discovery names follow
    # the defining module tree, including private modules behind a public alias.
    namespaces: dict[int, tuple[str, ...]] = {root: ()}
    modules = [root]
    while modules:
        parent = modules.pop()
        namespace = namespaces[parent]
        if parent != root:
            namespace += (string_value(index[parent]["name"], "missing module name"),)
        for child in children(parent):
            if child not in index or child in namespaces:
                continue
            namespaces[child] = namespace
            if kinds[child] == "module":
                modules.append(child)

    # Do not impose a second API contract on a trait implementation. Its
    # signature and examples belong to the trait. Rustdoc also synthesizes
    # external blanket implementations in the local crate's index.
    inherited: set[int] = set()
    compiler_details: set[int] = set()
    paths = object_fields(data["paths"], "missing rustdoc path table")
    methods: dict[int, set[int]] = defaultdict(set)
    owner_ids: dict[int, int] = {}
    for ident, kind in kinds.items():
        if kind == "trait":
            owner_ids.update((item, ident) for item in children(ident))
        if kind != "impl":
            continue
        impl = inner[ident]
        if impl["trait"] is not None or impl["is_synthetic"] or impl["blanket_impl"] is not None:
            inherited.update(children(ident))
            # The pinned compiler itself hides TrivialClone and Eq's field
            # check. Verify the resolved core trait, not an identifier alone.
            if impl["trait"] and "automatically_derived" in array_items(
                index[ident]["attrs"], "missing attributes"
            ):
                trait = object_fields(impl["trait"], "invalid derived trait")
                origin = object_fields(paths.get(str(trait["id"]), {}), "invalid trait path")
                if origin.get("crate_id") != 0:
                    if (
                        origin.get("path") == ["core", "clone", "TrivialClone"]
                        and not impl["items"]
                    ):
                        compiler_details.add(ident)
                    if origin.get("path") == ["core", "cmp", "Eq"]:
                        compiler_details.update(
                            child
                            for child in children(ident)
                            if index[child]["name"] == "assert_fields_are_eq"
                        )
        else:
            owner = object_fields(impl["for"], "missing impl type")
            if "resolved_path" in owner:
                path = object_fields(owner["resolved_path"], "missing impl path")
                type_id = integer_value(path["id"], "unknown impl type")
                methods[type_id].update(children(ident))
                owner_ids.update((item, type_id) for item in methods[type_id])

    def public_members(parent: int) -> Iterator[int]:
        """Yield locally defined public members, including transitive re-exports."""
        for member in children(parent):
            if member in index and (
                kinds[parent] == "trait" or index[member]["visibility"] == "public"
            ):
                yield member

    exported: set[int] = set()
    aliases: dict[int, set[str]] = defaultdict(set)
    pending = [root] if library else []
    while pending:
        current = pending.pop()
        if current in exported or current not in index:
            continue
        exported.add(current)
        kind = kinds[current]
        if kind == "use":
            dest = inner[current]["id"]
            if dest is not None:
                child = integer_value(dest, "invalid re-export")
                glob = inner[current]["is_glob"]
                if type(glob) is not bool:
                    raise ValueError("invalid rustdoc glob flag")
                if glob and kinds.get(child) == "module":
                    # pub use implementation::* exports its public members.
                    # Only a separate public path exports the module itself.
                    # Queue item IDs so chained and cyclic uses keep their identity.
                    pending.extend(public_members(child))
                else:
                    pending.append(child)
                    if not glob:
                        aliases[child].add(
                            string_value(inner[current]["name"], "invalid export alias")
                        )
        elif kind in {"module", "trait"}:
            pending.extend(public_members(current))
        for method in methods[current]:
            if index[method]["visibility"] == "public":
                pending.append(method)

    result: list[Contract] = []
    for ident, entry in index.items():
        kind = kinds[ident]
        attrs = array_items(entry["attrs"], "missing rustdoc attributes")
        if ident not in compiler_details and any(
            re.search(r"\bdoc\s*\(\s*hidden\b", str(attr)) for attr in attrs
        ):
            raise ValueError(f"{entry['name']}: hidden documentation")
        if kind in {"impl", "use", "extern_crate"}:
            continue
        if ident in inherited and not entry["docs"]:
            continue
        name = string_value(entry["name"], "unnamed local rustdoc definition")
        docs = string_value(entry["docs"] or "", "invalid item docs")
        span = entry["span"]
        location = f"generated item {ident}"
        if span is not None:
            site = object_fields(span, "invalid item span")
            location = f"{site['filename']}:{array_items(site['begin'], 'invalid source line')[0]}"
        fallible = ""
        owner_names: tuple[str, ...] = ()
        if kind == "function":
            owner_id = owner_ids.get(ident)
            if owner_id is not None and owner_id in index:
                owner_names = (
                    string_value(index[owner_id]["name"], "unnamed method owner"),
                    *sorted(aliases[owner_id]),
                )
            ret = object_fields(inner[ident]["sig"], "invalid function signature")["output"]
            if isinstance(ret, dict) and "resolved_path" in ret:
                path = object_fields(ret["resolved_path"], "invalid return type")
                tail = string_value(path["path"], "missing return type").split("::")[-1]
                if tail in {"Result", "Option"}:
                    fallible = tail
        result.append(
            Contract(
                name,
                kind,
                location,
                docs,
                ident in exported,
                tuple(sorted(aliases[ident])),
                fallible,
                owner_names,
                namespaces.get(owner_ids.get(ident, ident)),
            )
        )
    return sorted(result, key=lambda row: (row.location, row.name))


@dataclass(frozen=True)
class Doctest:
    """A pinned rustdoc discovery record. Original code includes hidden setup."""

    name: str
    code: str
    info: str
    negative: bool
    compile_only: bool
    problems: tuple[str, ...]
    returns_result: bool = False


def restricted_provider(name: str, code: str) -> bool:
    """Identify the single unnumbered provider restriction by source, owner and impl."""
    location = name.replace("\\", "/")
    return (
        re.fullmatch(
            r"(?:.*[/])?src/acquisition\.rs - (?:acquisition|measurements)::"
            r"AcquisitionOwner(?:<[^>]+>)? \(line \d+\)",
            location,
        )
        is not None
        and "use dashboard_core::acquisition::ConfigurationHandle;" in code.splitlines()
        and "impl ConfigurationHandle for Switching {" in code.splitlines()
    )


def verify_negative(case: Doctest, stderr: str) -> None:
    """Require the documented errors, excluding only rustc's final abort summary."""
    required = sorted(set(re.findall(r"\bE\d{4}\b", case.info)))
    actual: list[str] = []
    for line in stderr.splitlines():
        diagnostic = object_fields(json.loads(line), "invalid compiler diagnostic")
        if diagnostic.get("level") not in {"error", "warning"}:
            continue
        code = diagnostic.get("code")
        message = string_value(diagnostic["message"], "missing diagnostic message")
        if code is not None:
            reason = object_fields(code, "invalid diagnostic code")
            actual.append(string_value(reason["code"], "invalid error number"))
        elif not diagnostic.get("spans") and re.fullmatch(
            r"aborting due to \d+ previous errors?", message
        ):
            continue
        elif (
            not required
            and restricted_provider(case.name, case.code)
            and diagnostic["level"] == "error"
            and message == "trait cannot be implemented outside `dashboard_core`"
            and primary_line(diagnostic) == "impl ConfigurationHandle for Switching {"
            and any(
                child.get("level") == "note"
                and child.get("message") == "trait restricted here"
                and primary_line(child) == "pub impl(self) trait ConfigurationHandle {"
                for child in array_items(diagnostic["children"], "missing restriction note")
                if isinstance(child, dict)
            )
        ):
            # The pinned compiler has no E-number for impl(self). Both the
            # attempted implementation and the real declaration must match.
            actual.append("restricted provider")
        else:
            raise ValueError(f"{case.name}: unexpected compiler diagnostic {message}")
    if not required and restricted_provider(case.name, case.code):
        required = ["restricted provider"]
    if not required or sorted(actual) != required:
        raise ValueError(f"{case.name}: expected {required}, got {actual}")


def primary_line(diagnostic: Record) -> str:
    """Require a single unambiguous primary source line for an unnumbered error."""
    lines: list[str] = []
    for raw in array_items(diagnostic["spans"], "missing spans"):
        span = object_fields(raw, "invalid diagnostic span")
        if span["is_primary"] is True:
            for entry in array_items(span["text"], "missing source text"):
                text = object_fields(entry, "invalid source text")
                lines.append(string_value(text["text"], "missing source line").strip())
    return lines[0] if len(lines) == 1 else ""


def discover(data: Record, edition: str) -> list[Doctest]:
    """Reject skipped, malformed, silently permissive and unqualified negative tests."""
    if data["format_version"] != 2:
        raise ValueError("unknown rustdoc doctest schema")
    cases: list[Doctest] = []
    for raw in array_items(data["doctests"], "missing doctests"):
        test = object_fields(raw, "invalid doctest")
        attrs = object_fields(test["doctest_attributes"], "invalid test attributes")
        code = string_value(test["original_code"], "missing doctest source")
        info = string_value(attrs["original"], "missing fence info")
        name = string_value(test["name"], "missing test identity")
        if not name.startswith(f"{test['file']} - ") or not name.endswith(f"(line {test['line']})"):
            raise ValueError(f"inconsistent doctest source location: {name}")
        issues: list[str] = []
        if (
            attrs["ignore"] != "None"
            or attrs["rust"] is not True
            or attrs["unknown"]
            or attrs["test_harness"]
            or attrs["should_panic"]
        ):
            issues.append("ignored, unknown or unsupported doctest mode")
        if attrs["edition"] not in (None, edition):
            issues.append("doctest edition differs from the selected crate")
        if (
            attrs["compile_fail"]
            and not attrs["error_codes"]
            and not restricted_provider(name, code)
        ):
            issues.append("compile_fail needs a specific diagnostic code")
        generated = object_fields(test["doctest_code"], "rustdoc could not extract a valid doctest")
        wrapper = generated.get("wrapper")
        returns_result = (
            wrapper is not None
            and object_fields(wrapper, "invalid doctest wrapper")["returns_result"] is True
        )
        crate_level = string_value(generated["crate_level"], "missing doctest crate attributes")
        if not re.search(r"#!\[\s*(?:deny|forbid)\s*\([^)]*\bwarnings\b", crate_level):
            issues.append("doctest must enable deny(warnings) via the crate doc(test(attr(...)))")
        if re.search(r"#!\[\s*allow\s*\(", crate_level):
            issues.append("rustdoc injected a crate-wide allowance")
        issues.extend(issue.message for issue in rust(code, nested=True))
        cases.append(
            Doctest(
                name,
                code,
                info,
                attrs["compile_fail"] is True,
                attrs["no_run"] is True,
                tuple(issues),
                returns_result,
            )
        )
    return cases


def owns(item: Contract, case: Doctest, crate: str) -> bool:
    """Check the source, lexical module, owner and position of a discovered block."""
    location = re.fullmatch(r"(.+):([1-9]\d*)", item.location)
    test = re.fullmatch(r"(.+) - (.*?)\s*\(line ([1-9]\d*)\)", case.name)
    if not location or not test:
        return False
    if Path(location[1].replace("\\", "/")) != Path(test[1].replace("\\", "/")):
        return False
    if item.kind != "module" and int(test[3]) > int(location[2]):
        return False
    path = test[2].strip()
    if not path:
        return item.kind == "module" and item.name == crate
    if item.module is not None:
        prefix = "".join(name + "::" for name in item.module)
        if not path.startswith(prefix):
            return False
        path = path[len(prefix) :]
    if item.owner:
        return any(
            re.fullmatch(
                (r"(?:\w+::)*" if item.module is None else "")
                + rf"{re.escape(owner)}(?:<.*>)?::{re.escape(item.name)}",
                path,
            )
            for owner in item.owner
        )
    leaf = path.split("<", 1)[0].removesuffix("!")
    return leaf in {item.name, *item.aliases}


def reconcile(
    items: Sequence[Contract], cases: Sequence[Doctest], crate: str, executed: Sequence[str]
) -> tuple[list[Record], dict[str, Block], list[str]]:
    """Join expanded docs, discovered snippets, behavioral checks and unit test links."""
    unmatched: dict[tuple[str, str], list[Doctest]] = defaultdict(list)
    for discovered in cases:
        unmatched[discovered.code, discovered.info].append(discovered)
    report: list[Record] = []
    matched: dict[str, Block] = {}
    errors: list[str] = []
    for item in items:
        problems: list[str] = []
        if not item.docs.strip() or not re.search(r"\w", item.docs.split("# Examples")[0]):
            problems.append("missing documentation")
        names: list[str] = []
        positives: list[Block] = []
        negative = False
        for block in blocks(item.docs):
            candidates = unmatched[block.compiled, block.info]
            case = next((t for t in candidates if owns(item, t, crate)), None)
            if case is None:
                problems.append(
                    f"undiscovered or changed Rust example at documentation line {block.line}"
                )
                continue
            candidates.remove(case)
            names.append(case.name)
            matched[case.name] = block
            problems.extend(f"{case.name}: {issue}" for issue in case.problems)
            if case.negative:
                negative = True
            else:
                if case.compile_only and not re.search(
                    r"\b(?:requires?|needs?|cannot run|only runs?)\b.{3,}", item.docs, re.I
                ):
                    problems.append(f"{case.name}: no_run without an execution constraint")
                issues = inspect_example(item, block, crate)
                problems.extend(f"{case.name}: {issue}" for issue in issues)
                if block.example and not issues:
                    positives.append(block)
        required = item.public and (item.kind in BEHAVIORS or item.kind == "module")
        if (required or negative) and not positives:
            problems.append("missing working # Examples Rust block")
        if (
            required
            and item.fallible
            and not any(
                not inspect_example(item, block, crate, boundary=True) for block in positives
            )
        ):
            problems.append(f"missing {item.fallible} failure or boundary demonstration")
        link = None
        if not item.public and item.kind in {"function", "macro", "proc_macro"}:
            link = linked_test(item.docs, executed)
            if link is None:
                problems.append("missing documented scenario linked to an executed test")
        report.append(
            {
                "name": item.name,
                "kind": item.kind,
                "location": item.location,
                "public": item.public,
                "aliases": list(item.aliases),
                "owner": list(item.owner),
                "module": list(item.module) if item.module is not None else None,
                "docs_sha256": digest(item.docs),
                "doctests": names,
                "linked_test": link,
                "failures": problems,
            }
        )
        errors.extend(f"{item.location} {item.name}: {issue}" for issue in problems)
    for remaining in unmatched.values():
        errors.extend(
            f"{test.name}: discovered code differs from displayed documentation"
            for test in remaining
        )
    return report, matched, errors


def read_bounded(path: Path) -> str:
    """Bound even compressed test receipts before decoding them as UTF-8."""
    with gzip.open(path, "rb") if path.suffix == ".gz" else path.open("rb") as stream:
        contents = stream.read(MAX_BYTES + 1)
    if len(contents) > MAX_BYTES:
        raise ValueError(f"{path} exceeds documentation evidence bound")
    return contents.decode("utf-8")


def test_names(path: Path | None) -> list[str]:
    """Only successful test names from the corresponding matrix job count."""
    if path is None:
        return []
    names: list[str] = []
    for line in read_bounded(path).splitlines():
        if match := re.fullmatch(r"test ([\w:]+) \.\.\. ok", line):
            names.append(match[1])
        elif line.startswith("{"):
            event = object_fields(json.loads(line), "invalid test result")
            if event.get("type") == "test" and event.get("event") == "ok":
                names.append(string_value(event["name"], "missing test name"))
        elif line.startswith("test result: FAILED"):
            raise ValueError("unsuccessful unit test receipt")
    return names


class Tools:
    """Record exit codes and bound output from actual pinned tool invocations."""

    def __init__(self) -> None:
        self.commands: list[Record] = []

    def run(
        self,
        args: list[str],
        *,
        env: Mapping[str, str] | None = None,
        source: str | None = None,
        cwd: Path | None = None,
        expected: bool = False,
    ) -> str:
        command = (
            [args[0], "+" + PIN, *args[1:]] if args[0] in {"cargo", "rustdoc", "rustfmt"} else args
        )
        process = run_bounded(
            command,
            env=env,
            cwd=cwd,
            timeout=900,
            stdout_limit=MAX_BYTES,
            stderr_limit=MAX_BYTES,
            input_bytes=source.encode() if source is not None else None,
            on_stderr=(lambda _: None) if expected else None,
        )
        out = process.stdout.decode("utf-8")
        err = process.stderr.decode("utf-8")
        record: Record = {"args": command, "status": process.returncode}
        if source is not None:
            record["stdin_sha256"] = digest(source)
        self.commands.append(record)
        if expected and process.returncode:
            return err
        if process.returncode or expected or re.search(r"(?m)^\s*warning(?:\[.*?\])?:", err):
            record["diagnostic_tail"] = (out + err)[-4096:]
            raise ValueError(
                f"{args[0]} returned {process.returncode} or unexpected diagnostics:\n"
                f"{record['diagnostic_tail']}"
            )
        return out

    def cargo(self, args: list[str], env: Mapping[str, str]) -> list[Record]:
        """Split Cargo's JSON records from libtest and rustdoc stdout."""
        output = self.run(["cargo", *args], env=env)
        return [
            object_fields(json.loads(line), "invalid tool record")
            for line in output.splitlines()
            if line.strip()
        ]


def formatting(tools: Tools, snippets: Sequence[tuple[str, str]], edition: str) -> None:
    """Apply the same nightly doc-comment formatter to hidden and visible Rust."""
    if not snippets:
        return
    owners: list[str] = []
    lines: list[str] = []
    for owner, code in snippets:
        # Feed the exact de-hidden code to rustfmt, which otherwise leaves
        # invisible setup lines unchanged. Never write into a source file.
        lines.extend(
            [
                "//! \x60\x60\x60rust",
                *["//! " + s if s else "//!" for s in code.split("\n")],
                "//! \x60\x60\x60",
                "//!",
            ]
        )
        owners.extend([owner] * (len(lines) - len(owners)))
    source = "\n".join(lines[:-1]) + "\n"
    formatted = tools.run(
        [
            "rustfmt",
            "--edition",
            edition,
            "--config-path",
            str(ROOT / "rustfmt.toml"),
            "--emit",
            "stdout",
        ],
        source=source,
    )
    actual = formatted.splitlines()
    if actual != lines[:-1]:
        for i, original in enumerate(lines[:-1]):
            if i >= len(actual) or actual[i] != original:
                raise ValueError(
                    f"{owners[i]}: Rust documentation formatting differs near {original!r}"
                )
        raise ValueError(f"{owners[-1]}: Rust documentation formatting added unexpected lines")


def select_target(metadata: Record, args: argparse.Namespace) -> tuple[Record, Record, list[str]]:
    """Resolve the actual Cargo package and selector without inferring filenames."""
    selected = [
        (kind, getattr(args, kind))
        for kind in ("bin", "example", "bench", "test")
        if getattr(args, kind) is not None
    ]
    kind, name = selected[0] if selected else ("lib", None)
    packages = [
        object_fields(p, "invalid package")
        for p in array_items(metadata["packages"], "missing packages")
    ]
    (package,) = [pkg for pkg in packages if pkg["name"] == args.package]
    targets = [
        object_fields(t, "invalid target")
        for t in array_items(package["targets"], "missing targets")
    ]
    (chosen,) = [t for t in targets if t["kind"] == [kind] and (name is None or t["name"] == name)]
    return package, chosen, ["--" + kind, *([name] if name is not None else [])]


def rustdoc_flags(target: str, *, testing: bool = False) -> dict[str, str]:
    """Retain the matrix flags and require warnings-as-errors and the real ARM CPU."""
    env = os.environ.copy()
    extra = ["-Dwarnings"]
    if target == ARM:
        extra.append("-Ctarget-cpu=cortex-m33")
    if testing:
        extra.extend(
            ["-Zunstable-options", "--display-doctest-warnings", "--doctest-build-arg=-Dwarnings"]
        )
    var, separator = (
        ("CARGO_ENCODED_RUSTDOCFLAGS", "\x1f")
        if "CARGO_ENCODED_RUSTDOCFLAGS" in env
        else ("RUSTDOCFLAGS", " ")
    )
    env[var] = separator.join(value for value in [env.get(var), *extra] if value)
    return env


def require_completion(events: Sequence[Record]) -> None:
    """Reject missing, contradictory or non-boolean Cargo completion receipts."""
    finished = [e.get("success") for e in events if e.get("reason") == "build-finished"]
    if len(finished) != 1 or finished[0] is not True:
        raise ValueError("missing successful Cargo completion")


def artifacts(events: Sequence[Record], package: Record, selected: Record) -> Record:
    """A fresh cargo rustdoc invocation must identify exactly the requested target."""
    require_completion(events)
    (result,) = [
        e
        for e in events
        if e.get("reason") == "compiler-artifact"
        and e["package_id"] == package["id"]
        and e["target"] == selected
    ]
    if result["fresh"] is not False:
        raise ValueError("cargo rustdoc did not run freshly for this selector")
    return result


def lint_args(package: Record, workspace: Path) -> list[str]:
    """Carry inherited policy and the reviewed Clippy selection into extracted examples."""
    manifest = Path(string_value(package["manifest_path"], "missing package manifest"))
    lints = tomllib.loads(manifest.read_text(encoding="utf-8")).get("lints", {})
    if lints.get("workspace"):
        lints = tomllib.loads((workspace / "Cargo.toml").read_text(encoding="utf-8"))["workspace"][
            "lints"
        ]
    flags = {
        "-Dwarnings",
        "-Dclippy::all",
        "-Dclippy::default",
        "-Dclippy::pedantic",
        *(f"-Dclippy::{key}" for key in CARGO_CHECKS),
        "-Dclippy::nursery",
    }
    flags.update("-D" + lint for group in GATES.values() for lint in group)
    for tool, prefix in (("rust", ""), ("clippy", "clippy::")):
        for lint, rule in lints.get(tool, {}).items():
            level = rule if isinstance(rule, str) else rule["level"]
            if level not in {"deny", "forbid"}:
                raise ValueError(f"weakened {tool} lint {lint} in snippet policy")
            flags.add(("-F" if level == "forbid" else "-D") + prefix + lint)
    return sorted(flags)


def direct_units(
    graph: Record, package: Record, crate: str, target: str, features: Sequence[str], mode: str
) -> dict[str, Record]:
    """Bind extern aliases to direct units of the selected Cargo build or host doctest."""
    if integer_value(graph["version"], "invalid Cargo graph version") != 1:
        raise ValueError("unsupported Cargo unit graph")
    units = array_items(graph["units"], "missing Cargo units")

    def unit(index: object) -> Record:
        position = integer_value(index, "invalid Cargo unit index")
        if not 0 <= position < len(units):
            raise ValueError("Cargo unit index out of bounds")
        return object_fields(units[position], "invalid Cargo unit")

    (root_index,) = array_items(graph["roots"], "missing Cargo root")
    root = unit(root_index)
    selected = object_fields(root["target"], "missing Cargo root target")
    if (
        root["pkg_id"] != package["id"]
        or root["mode"] != mode
        or mode not in {"build", "doctest"}
        or root["platform"] != target
        or root["features"] != list(features)
        or selected["kind"] != ["lib"]
        or selected["name"] != crate
    ):
        raise ValueError(f"mismatched Cargo root for {crate}")

    # Cargo test --doc names the tested library as an edge, whereas
    # cargo build --lib makes the library itself the root.
    direct = {crate: root} if mode == "build" else {}
    for value in array_items(root["dependencies"], "missing Cargo dependency edges"):
        edge = object_fields(value, "invalid Cargo dependency edge")
        alias = string_value(edge["extern_crate_name"], "missing extern name")
        item = unit(edge["index"])
        dep = object_fields(item["target"], "missing Cargo dependency target")
        kind = dep["kind"]
        if kind == ["custom-build"] and item["mode"] == "run-custom-build":
            continue
        if (
            item["mode"] != "build"
            or kind not in (["lib"], ["rlib"], ["proc-macro"])
            or item["platform"] != (None if kind == ["proc-macro"] else target)
            or edge.get("noprelude") is not False
            or not alias
            or alias in direct
        ):
            raise ValueError(f"invalid or ambiguous Cargo edge for {alias}")
        direct[alias] = item
    own = direct.get(crate)
    if (
        own is None
        or own["pkg_id"] != package["id"]
        or own["target"] != selected
        or own["features"] != list(features)
    ):
        raise ValueError(f"missing or mismatched tested library for {crate}")
    return direct


def check_profile(actual: Record, planned: Record, alias: str, *, test: bool) -> None:
    """Check all profile fields emitted by Cargo, keeping booleans distinct from integers."""
    if (
        actual["test"] is not test
        or actual["opt_level"] != planned["opt_level"]
        or type(actual["debuginfo"]) is not type(planned["debuginfo"])
        or actual["debuginfo"] != planned["debuginfo"]
        or any(
            type(actual[key]) is not bool or actual[key] is not planned[key]
            for key in ("debug_assertions", "overflow_checks")
        )
    ):
        raise ValueError(f"mismatched build profile for {alias}")


def dependencies(
    events: Sequence[Record], direct: Mapping[str, Record], crate: str, target: str, build_dir: Path
) -> tuple[list[str], dict[str, str], Record]:
    """Match the pinned unit graph to emitted artifacts, retaining transitive search paths."""
    require_completion(events)
    dirs: set[str] = set()
    externs: dict[str, str] = {}
    profile: Record | None = None
    for event in events:
        if event.get("reason") != "compiler-artifact":
            continue
        entry = object_fields(event["target"], "missing compiler target")
        proc_macro = entry["kind"] == ["proc-macro"]
        if not proc_macro and entry["kind"] not in (["lib"], ["rlib"]):
            continue
        for name in array_items(event["filenames"], "missing artifacts"):
            path = Path(string_value(name, "invalid artifact"))
            if path.suffix not in ({".dll", ".so", ".dylib"} if proc_macro else {".rmeta"}):
                continue
            # A build dependency can have the same ID, features and target name
            # as a firmware dependency. Ignore target names in ancestor paths.
            relative = path.resolve(strict=True).relative_to(build_dir.resolve(strict=True))
            if (relative.parts[0] == target) == proc_macro:
                continue
            dirs.add(str(path.parent))
            for alias, unit in direct.items():
                if (
                    unit["pkg_id"] != event["package_id"]
                    or unit["target"] != entry
                    or unit["features"] != event["features"]
                ):
                    continue
                actual = object_fields(event["profile"], "missing build profile")
                planned = object_fields(unit["profile"], "missing planned profile")
                check_profile(actual, planned, alias, test=False)
                if alias in externs:
                    raise ValueError(f"ambiguous dependency artifact for {alias}")
                externs[alias] = str(path)
                if alias == crate:
                    profile = actual
    missing = direct.keys() - externs.keys()
    if missing or profile is None:
        raise ValueError(f"missing compiled artifacts for {crate} on {target}: {sorted(missing)}")
    return ["-Ldependency=" + path for path in sorted(dirs)], externs, profile


def strict_snippets(
    tools: Tools,
    package: Record,
    workspace: Path,
    crate: str,
    target: str,
    edition: str,
    features: Sequence[str],
    cases: Sequence[Doctest],
    build: Sequence[Record],
    direct: Mapping[str, Record],
    build_dir: Path,
) -> set[str]:
    """Compile the real snippets without rustdoc's generated allowances or helper calls."""
    dirs, externs, profile = dependencies(build, direct, crate, target, build_dir)
    driver = tools.run(["rustup", "which", "--toolchain", PIN, "clippy-driver"]).strip()
    path = Path(string_value(package["manifest_path"], "invalid manifest")).parent
    flags = [
        driver,
        "--edition",
        edition,
        "--target",
        target,
        "--emit=metadata",
        "--error-format=json",
        *lint_args(package, workspace),
        *dirs,
    ]
    flags.extend(f'--cfg=feature="{feature}"' for feature in features)
    flags.append("-Copt-level=" + string_value(profile["opt_level"], "missing optimization level"))
    for option in ("debug_assertions", "overflow_checks"):
        if type(profile[option]) is not bool:
            raise ValueError(f"invalid profile flag {option}")
        flags.append(f"-C{option.replace('_', '-')}={'yes' if profile[option] else 'no'}")
    if target == ARM:
        flags.extend(["-Ctarget-cpu=cortex-m33", "-Cpanic=abort", "--crate-type=lib"])
    env = {**os.environ, "CARGO_MANIFEST_DIR": str(path), "RUSTUP_TOOLCHAIN": PIN}
    checked: set[str] = set()
    with tempfile.TemporaryDirectory(prefix="rustdoc-check-") as directory:
        for case in cases:
            tokens = set(words(case.code))
            imports = [
                f"--extern={name}={file}" for name, file in externs.items() if name in tokens
            ]
            source = f"//! Check the documented behavior at `{case.name}`.\n"
            source += f"#![feature({', '.join(GATES)})]\n"
            if target == ARM:
                source += "#![no_std]\n"
            if re.search(r"(?m)^\s*fn\s+main\s*\(", case.code):
                source += case.code
            else:
                if case.returns_result:
                    # Import only the module. Bringing Debug into scope would
                    # change method lookup inside the documented source.
                    fmt_alias = "dashboard_doc_fmt_" + digest(case.code)[:16]
                    while fmt_alias in tokens:
                        fmt_alias += "_"
                    source += f"use core::fmt as {fmt_alias};\n"
                source += (
                    "/// Evaluate the documented input and verify its observable result.\n"
                    "///\n"
                    "/// # Panics\n"
                    "/// Panics if the library result violates an assertion in the example.\n"
                )
                if case.returns_result:
                    source += (
                        "///\n"
                        "/// # Errors\n"
                        "/// Returns the first error propagated by the original example.\n"
                    )
                if target == ARM:
                    source += "#[inline]\npub "
                source += "fn main()"
                if case.returns_result:
                    source += f" -> Result<(), impl {fmt_alias}::Debug>"
                source += " {\n" + case.code + "\n}\n"
            # Cargo records this trait declaration relative to the workspace.
            # Rustc needs that base to populate the external note's source text.
            # Keep package-relative inputs and CARGO_MANIFEST_DIR for other cases.
            provider = (
                case.negative
                and not re.search(r"\bE\d{4}\b", case.info)
                and restricted_provider(case.name, case.code)
            )
            err = tools.run(
                [*flags, *imports, "--out-dir", directory, "--crate-name", "doc_example", "-"],
                source=source,
                cwd=workspace if provider else path,
                expected=case.negative,
                env=env,
            )
            if case.negative:
                verify_negative(case, err)
            checked.add(case.name)
    return checked


def audit_target(
    tools: Tools, args: argparse.Namespace, report: Record, errors: list[str], host: str
) -> None:
    """Run all compatible checks for this exact package, target, features and profile."""
    target = string_value(args.target, "missing target")
    if target not in {host, ARM, "wasm32-unknown-unknown"}:
        raise ValueError(f"unsupported target {target}")
    env = rustdoc_flags(target)
    (metadata,) = tools.cargo(["metadata", "--locked", "--format-version", "1", "--no-deps"], env)
    package, selected, selector = select_target(metadata, args)
    library = selector == ["--lib"]
    crate = string_value(selected["name"], "missing target name").replace("-", "_")
    edition = string_value(selected["edition"], "missing target edition")
    common = [
        "--locked",
        "--package",
        args.package,
        "--target",
        target,
        "--message-format=json-render-diagnostics",
    ]
    if args.release:
        common.append("--release")
    if args.no_default_features:
        common.append("--no-default-features")
    if args.all_features:
        common.append("--all-features")
    if args.features:
        common.extend(["--features", args.features])
    report["configuration"] = [*common, *selector]
    report["edition"] = edition
    flags = ["rustdoc", *common, *selector, "--", "-Zunstable-options"]
    if selector[0] in {"--test", "--bench"}:
        from rust_matrix import audit_check_output, documentation_externs

        flags.extend(["--cfg", "test"])
        if any(
            object_fields(t, "invalid target")["kind"] == ["lib"]
            for t in array_items(package["targets"], "missing package targets")
        ):
            # Keep the independent broad prerequisite. Select the imports
            # from an additional check of this exact target and panic profile.
            build_dir = Path(string_value(metadata["target_directory"], "missing target directory"))

            source = Path(string_value(selected["src_path"], "missing selector path"))

            def prerequisite(command: list[str]) -> str:
                """Verify Cargo completion, diagnostics and generated files for both checks."""
                output = tools.run(["cargo", *command], env=env)
                if "--unit-graph" not in command:
                    audit_check_output(output, build_dir, command, args.package, target, source)
                return output

            prerequisite(["check", *common, "--all-targets"])
            manifest = Path(string_value(package["manifest_path"], "missing manifest"))
            flags.extend(
                documentation_externs(
                    prerequisite,
                    [*common, *selector],
                    manifest,
                    source,
                    target,
                    build_dir,
                )
            )
    public = tools.cargo(
        [*flags, "--output-format=json", "--document-private-items", "--document-hidden-items"], env
    )
    artifact = artifacts(public, package, selected)
    features = [
        string_value(feature, "invalid selected feature")
        for feature in array_items(artifact["features"], "missing active features")
    ]
    report["features"] = features
    path = (
        Path(string_value(metadata["target_directory"], "missing target directory"))
        / target
        / "doc"
        / f"{crate}.json"
    )
    api = object_fields(json.loads(read_bounded(path)), "invalid rustdoc JSON")
    items = contracts(api, crate, target, library=library)
    if not items:
        raise ValueError("unexpected empty rustdoc coverage")
    discovery = tools.cargo([*flags, "--output-format=doctest"], env)
    if artifacts(discovery, package, selected)["features"] != features:
        raise ValueError("rustdoc and doctest feature mismatch")
    (data,) = [event for event in discovery if "doctests" in event]
    cases = discover(data, edition)
    inventory, matched, missing = reconcile(items, cases, crate, test_names(args.test_results))
    errors.extend(missing)
    report["items"] = inventory
    tests: list[Record] = []
    report["tests"] = tests
    for case in cases:
        visible = words(matched[case.name].displayed) if case.name in matched else []
        tests.append(
            {
                "name": case.name,
                "compiled_sha256": digest(case.code),
                "displayed_sha256": digest(matched[case.name].displayed)
                if case.name in matched
                else None,
                "info": case.info,
                "assertions": sum(
                    word in {"assert", "assert_eq", "assert_ne"} and visible[i + 1 : i + 2] == ["!"]
                    for i, word in enumerate(visible)
                ),
                "discovered": False,
                "result": "unverified",
                "clippy": False,
            }
        )
    if not cases:
        if library:
            errors.append("unexpected zero doctests for library")
        if not library or target != host:
            return
    try:
        formatting(tools, [(c.name, c.code) for c in cases], edition)
    except ValueError as exc:
        errors.append(str(exc))
    if not library or selected["doctest"] is not True:
        errors.append(
            "Rust blocks outside a doctested library require a verified executable harness"
        )
        return
    names = [c.name for c in cases]
    if target == host:
        # Cargo's configured ARM runner writes hardware. Never dispatch any
        # test command for a foreign triple, including a listing operation.
        selection = ["test", *common, "--doc"]
        command = [*selection, "--", "-Z", "unstable-options", "--format", "json"]
        tested = rustdoc_flags(target, testing=True)
        listing = tools.cargo([*command, "--list"], tested)
        results(names, (e for e in listing if "type" in e), discovery=True)
        for row in tests:
            row["discovered"] = True
        build = tools.cargo(command, tested)
        results(names, (e for e in build if "type" in e), discovery=False)
        for case, row in zip(cases, tests, strict=True):
            row["result"] = (
                "compile_fail" if case.negative else "compiled" if case.compile_only else "executed"
            )
    else:
        selection = ["build", *common, "--lib"]
        build = tools.cargo(selection, env)
    (graph,) = tools.cargo([*selection, "-Zunstable-options", "--unit-graph"], env)
    direct = direct_units(
        graph, package, crate, target, features, "doctest" if target == host else "build"
    )
    build_dir = Path(string_value(metadata["build_directory"], "missing Cargo build directory"))
    workspace = Path(string_value(metadata["workspace_root"], "missing workspace"))
    checked = strict_snippets(
        tools, package, workspace, crate, target, edition, features, cases, build, direct, build_dir
    )
    for case, row in zip(cases, tests, strict=True):
        row["clippy"] = case.name in checked
        if target != host and row["clippy"]:
            row["result"] = "compile_fail" if case.negative else "compiled"


def coverage(document: Record) -> Counter[tuple[str, ...]]:
    """Keep owners and execution modes distinct across harmless line moves."""
    counts: Counter[tuple[str, ...]] = Counter()
    if document["pin"] != PIN or document["errors"]:
        raise ValueError("coverage comparison requires a successful pinned report")
    for raw in array_items(document["items"], "missing inventory"):
        item = object_fields(raw, "invalid item")
        kind = string_value(item["kind"], "missing kind")
        name = string_value(item["name"], "missing name")
        file = (
            string_value(item["location"], "missing location").rsplit(":", 1)[0].replace("\\", "/")
        )
        scope = tuple(
            string_value(part, "invalid owner path")
            for key in ("module", "owner")
            for part in array_items(item.get(key) or [], "invalid owner segments")
        )
        if item["public"] is True:
            counts["api", file, *scope, kind, name] += 1
            for alias in array_items(item["aliases"], "missing aliases"):
                counts["alias", file, *scope, kind, string_value(alias, "missing alias")] += 1
        if item["linked_test"]:
            counts[
                "scenario",
                file,
                *scope,
                kind,
                name,
                string_value(item["linked_test"], "missing test identity"),
            ] += 1
    for raw in array_items(document["tests"], "missing test evidence"):
        test = object_fields(raw, "invalid test result")
        name = string_value(test["name"], "missing doctest name").replace("\\", "/")
        owner = re.sub(r"\s*\(line \d+\)$", "", name)
        mode = string_value(test["result"], "missing test outcome")
        if mode not in {"executed", "compiled", "compile_fail"} or test["clippy"] is not True:
            raise ValueError(f"{name}: unverified baseline evidence")
        counts["doctest", owner, mode] += 1
        counts["assertions", owner, mode] += integer_value(test["assertions"], "missing assertions")
    if not document["items"]:
        raise ValueError("empty API comparison report")
    return counts


def compare(prior: Record, current: Record) -> list[str]:
    """A trusted report for another platform, feature set or selector cannot stand in."""
    for field in ("configuration", "features", "edition"):
        if prior[field] != current[field]:
            raise ValueError(f"baseline {field} mismatch")
    losses = coverage(prior) - coverage(current)
    return [f"reduced coverage for {' '.join(key)} by {n}" for key, n in sorted(losses.items())]


def verified_snippets(path: Path) -> set[tuple[str, str, str]]:
    """Extract only actually exercised examples with checked code and display identities."""
    document = object_fields(json.loads(read_bounded(path)), "invalid coverage report")
    if document["pin"] != PIN or document["errors"] or document.get("edition") != "2024":
        raise ValueError(f"{path}: incomplete or mismatched example report")
    matched: set[tuple[str, str, str]] = set()
    for case in array_items(document["tests"], "missing test report"):
        test = object_fields(case, "invalid test receipt")
        if (
            test["clippy"] is True
            and test["discovered"] is True
            and test["result"] in {"executed", "compile_fail"}
        ):
            matched.add(
                (
                    string_value(test["compiled_sha256"], "missing compiled hash"),
                    string_value(test["displayed_sha256"], "missing display hash"),
                    string_value(test["info"], "missing fence info"),
                )
            )
    return matched


def markdown(tools: Tools, reports: Path, report: Record, errors: list[str]) -> None:
    """Require external Rust to share exact source with a successful checked example."""
    matched: set[tuple[str, str, str]] = set()
    for path in sorted(reports.glob("*.json")):
        try:
            matched.update(verified_snippets(path))
        except ValueError as exc:
            errors.append(str(exc))
    check_markdown(tools, matched, report, errors)


def check_markdown(
    tools: Tools, matched: set[tuple[str, str, str]], report: Record, errors: list[str]
) -> None:
    """Apply identical Markdown validation to serial or merged release evidence."""
    if not matched:
        errors.append("no successful example receipts available for Markdown")
    files = tools.run(
        [
            "git",
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--",
            "*.md",
        ],
        cwd=ROOT,
    )
    if not files.endswith("\0"):
        raise ValueError("invalid or empty Git Markdown inventory")
    snippets: list[tuple[str, str]] = []
    for name in files[:-1].split("\0"):
        source = ROOT / name
        if source.is_symlink() or not source.resolve(strict=True).is_relative_to(ROOT):
            raise ValueError(f"unsafe Markdown path {name}")
        for block in blocks(read_bounded(source), external=True):
            location = f"{name}:{block.line}"
            snippets.append((location, block.compiled))
            if (digest(block.compiled), digest(block.displayed), block.info) not in matched:
                errors.append(f"{location}: Markdown snippet lacks matching tested source")
    report["markdown"] = [name for name, _ in snippets]
    formatting(tools, snippets, "2024")


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--package")
    parser.add_argument("--target")
    parser.add_argument("--features")
    parser.add_argument("--all-features", action="store_true")
    parser.add_argument("--no-default-features", action="store_true")
    parser.add_argument("--release", action="store_true")
    parser.add_argument("--report", type=Path)
    parser.add_argument("--baseline-report", type=Path)
    parser.add_argument("--test-results", type=Path)
    parser.add_argument("--markdown", action="store_true")
    parser.add_argument("--reports-dir", type=Path)
    selector = parser.add_mutually_exclusive_group()
    selector.add_argument("--lib", action="store_true")
    for kind in ("bin", "test", "example", "bench"):
        selector.add_argument("--" + kind)
    args = parser.parse_args(argv)
    if args.markdown and not args.reports_dir:
        parser.error("--markdown requires --reports-dir")
    if args.baseline_report and (
        args.markdown or (args.report and args.report.resolve() == args.baseline_report.resolve())
    ):
        parser.error("--baseline-report requires a separate target comparison report")
    if not args.markdown and not (args.package and args.target):
        parser.error("choose --package and --target")
    tools = Tools()
    errors: list[str] = []
    report: Record = {"pin": PIN, "commands": tools.commands, "errors": errors}
    try:
        version = tools.run(["rustdoc", "-Vv"])
        if f"commit-hash: {COMMIT}\n" not in version:
            raise ValueError("unexpected rustdoc version")
        report["rustdoc"] = version
        if args.markdown:
            markdown(tools, args.reports_dir, report, errors)
        else:
            (host,) = [
                line.removeprefix("host: ")
                for line in version.splitlines()
                if line.startswith("host: ")
            ]
            audit_target(tools, args, report, errors, host)
            if args.baseline_report and not errors:
                previous = read_bounded(args.baseline_report)
                report["baseline_sha256"] = digest(previous)
                errors.extend(
                    compare(object_fields(json.loads(previous), "invalid baseline"), report)
                )
    except (
        AssertionError,
        KeyError,
        ValueError,
        TypeError,
        OSError,
        RuntimeError,
        subprocess.SubprocessError,
    ) as exc:
        errors.append(f"coverage unavailable: {exc}")
    if args.report:
        args.report.parent.mkdir(parents=True, exist_ok=True)
        args.report.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    for problem in errors:
        print(problem, file=sys.stderr)
    print(f"Rust documentation coverage: {len(errors)} failures")
    return int(bool(errors))


if __name__ == "__main__":
    raise SystemExit(main())
