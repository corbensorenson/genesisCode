"""Read integration test source with its unconditional, local Rust includes."""

from __future__ import annotations

import re
from pathlib import Path, PurePosixPath


class RustTestSourceError(ValueError):
    pass


_INCLUDE_TOKEN = re.compile(r"\binclude\s*!")
_INCLUDE_LINE = re.compile(
    r'[ \t]*include[ \t]*![ \t]*\([ \t]*"((?:[A-Za-z0-9_-]+/)*[A-Za-z0-9_-]+\.rs)"'
    r'[ \t]*\)[ \t]*;[ \t]*(?://[^\n]*)?(?:\n|$)'
)
_RAW_STRING = re.compile(r'(?:br|r)(#+)?"')
_CHAR = re.compile(r"'(?:\\.|[^\\'\n])'")


def mask_rust(source: str) -> str:
    """Replace Rust comments and literals without shifting source offsets."""
    masked = list(source)
    index = 0
    state = "code"
    depth = 0
    raw_hashes = 0

    while index < len(source):
        if state == "code":
            raw = _RAW_STRING.match(source, index)
            character = _CHAR.match(source, index)
            if source.startswith("//", index) or source.startswith("/*", index):
                masked[index:index + 2] = "  "
                state = "line" if source[index + 1] == "/" else "block"
                depth = 1
                index += 2
            elif raw:
                raw_hashes = len(raw.group(1) or "")
                masked[index:raw.end()] = " " * (raw.end() - index)
                index = raw.end()
                state = "raw"
            elif character:
                masked[index:character.end()] = " " * (character.end() - index)
                index = character.end()
            elif source.startswith('b"', index) or source[index] == '"':
                width = 2 if source.startswith('b"', index) else 1
                masked[index:index + width] = " " * width
                index += width
                state = "string"
            else:
                index += 1
        elif state == "line":
            if source[index] == "\n":
                state = "code"
            else:
                masked[index] = " "
            index += 1
        elif state == "block":
            if source.startswith("/*", index) or source.startswith("*/", index):
                depth += 1 if source[index] == "/" else -1
                masked[index:index + 2] = "  "
                index += 2
                if not depth:
                    state = "code"
            else:
                masked[index] = " "
                index += 1
        elif state == "string":
            masked[index] = " "
            if source[index] == "\\":
                index += 1
                if index < len(source):
                    masked[index] = " "
            elif source[index] == '"':
                state = "code"
            index += 1
        else:
            end = '"' + "#" * raw_hashes
            if source.startswith(end, index):
                masked[index:index + len(end)] = " " * len(end)
                index += len(end)
                state = "code"
            else:
                masked[index] = " "
                index += 1

    if state not in ("code", "line"):
        raise RustTestSourceError("unterminated Rust token while checking test custody")
    return "".join(masked)


def read_test_source(root: Path, relative: str, overrides=None) -> str:
    """Follow literal top-level includes that Rust compiles into this test module."""
    root = root.resolve()
    entry = PurePosixPath(relative)
    if len(entry.parts) < 4 or entry.parts[0] != "crates" or entry.parts[2] != "tests":
        raise RustTestSourceError(f"not an integration test source: {relative}")
    tests = root.joinpath(*entry.parts[:3])
    overlays = overrides or {}
    active: set[PurePosixPath] = set()

    def expand(name: PurePosixPath) -> str:
        if name in active:
            raise RustTestSourceError(f"cyclic Rust test include: {name}")
        path = root / name
        if not path.is_relative_to(tests) or path.resolve() != path or not path.is_file():
            raise RustTestSourceError(f"invalid local Rust test source: {name}")
        try:
            source = overlays[name.as_posix()] if name.as_posix() in overlays else path.read_text(encoding="utf-8")
        except (OSError, UnicodeError) as error:
            raise RustTestSourceError(f"cannot read Rust test source {name}: {error}") from error

        if "include" not in source:
            return source
        masked = mask_rust(source)
        active.add(name)
        output = []
        cursor = 0
        try:
            for token in _INCLUDE_TOKEN.finditer(masked):
                line_start = source.rfind("\n", 0, token.start()) + 1
                directive = _INCLUDE_LINE.match(source, line_start)
                prefix = masked[:token.start()]
                prior = prefix.rstrip()
                if (directive is None or masked[line_start:token.start()].strip()
                        or (prior and prior[-1] not in ";}")
                        or any(prefix.count(a) != prefix.count(b) for a, b in ("()", "[]", "{}"))):
                    raise RustTestSourceError(f"unsupported Rust test include in {name}")
                output.append(source[cursor:line_start])
                output.append(expand(name.parent / directive.group(1)))
                output.append("\n")
                cursor = directive.end()
        finally:
            active.remove(name)
        output.append(source[cursor:])
        return "".join(output)

    return expand(entry)
