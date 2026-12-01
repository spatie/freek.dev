"""Data-only MySQL dumps: parse literals, never execute supplied SQL or client commands."""

import decimal
import itertools
import os
from pathlib import Path
import re
import stat
import subprocess
import threading
import zlib

import copy_preview as copy


STATEMENT_CAP = 2 * 1024 * 1024
TOKEN = re.compile(r"\s+|--(?=\s)[^\n]*(?:\n|$)|\#[^\n]*(?:\n|$)|/\*.*?\*/|"
                   r"`[a-zA-Z_][a-zA-Z0-9_]*`|'(?:[^'\\]|\\.|'')*'|"
                   r"0x[0-9a-fA-F]+|[-+]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][-+]?\d+)?|"
                   r"@@?[a-zA-Z_][a-zA-Z0-9_]*|[a-zA-Z_][a-zA-Z0-9_]*|[(),=]", re.S)
VARIABLES = {"CHARACTER_SET_CLIENT", "CHARACTER_SET_RESULTS", "COLLATION_CONNECTION",
             "TIME_ZONE", "UNIQUE_CHECKS", "FOREIGN_KEY_CHECKS", "SQL_MODE", "SQL_NOTES"}
ESCAPES = {"0": "\0", "b": "\b", "n": "\n", "r": "\r", "t": "\t", "Z": "\x1a",
           "\\": "\\", "'": "'", '"': '"'}


def rejected():
    return copy.CopyError("Supplied dump is outside the data-only literal INSERT contract")


def statements(chunks, cap=STATEMENT_CAP):
    buffer, index, quote, escaped, comment = bytearray(), 0, None, False, None
    for chunk in itertools.chain(chunks, [b"\n"]):
        buffer.extend(chunk)
        start = 0
        while index + 1 < len(buffer):
            value, following = buffer[index], buffer[index + 1]
            if comment == "line":
                if value == 10:
                    comment = None
            elif comment == "block":
                if value == 42 and following == 47:
                    comment = None
                    index += 1
            elif quote:
                if escaped:
                    escaped = False
                elif value == 92 and quote == 39:
                    escaped = True
                elif value == quote:
                    if following == quote:
                        index += 1
                    else:
                        quote = None
            elif value in (39, 96):
                quote = value
            elif value == 35 or (value == 45 and following == 45):
                comment = "line"
            elif value == 47 and following == 42:
                comment = "block"
                index += 1
            elif value == 59:
                yield bytes(buffer[start:index])
                start = index + 1
            index += 1
            if index - start > cap:
                raise copy.CopyError("Supplied SQL statement cap exceeded")
        if start:
            del buffer[:start]
            index -= start
        if len(buffer) > cap:
            raise copy.CopyError("Supplied SQL statement cap exceeded")
    if quote or comment == "block":
        raise rejected()
    tail = bytes(buffer).strip()
    if tail and tail != b";":
        # Only ordinary comments may follow the last terminated statement.
        if tokens(tail):
            raise rejected()


def tokens(statement):
    try:
        text = statement.decode("utf8")
    except UnicodeError:
        raise rejected() from None
    result, position = [], 0
    while position < len(text):
        match = TOKEN.match(text, position)
        if match is None:
            raise rejected()
        value = match[0]
        position = match.end()
        if value.isspace() or value.startswith(("--", "#")):
            continue
        if value.startswith("/*"):
            if value.startswith("/*!"):
                body = re.sub(r"^\d{5,6}\s*", "", value[3:-2]).strip()
                result.extend(tokens(body.encode()))
            elif value.startswith("/*M!") and value != "/*M!999999\\- enable the sandbox mode */":
                raise rejected()
            continue
        result.append(value)
    return result


def string(value):
    if not value.startswith("'"):
        raise rejected()
    result, index = [], 1
    while index < len(value) - 1:
        character = value[index]
        if character == "\\":
            index += 1
            if value[index] not in ESCAPES:
                raise rejected()
            character = ESCAPES[value[index]]
        elif character == "'":
            index += 1
            if value[index] != "'":
                raise rejected()
        result.append(character)
        index += 1
    return "".join(result)


def column(value):
    if not re.fullmatch(r"`[a-zA-Z_][a-zA-Z0-9_]*`", value):
        raise rejected()
    return value[1:-1]


def parse(statement):
    values = tokens(statement)
    if not values:
        return None
    upper = [value.upper() for value in values]
    if upper[:2] == ["SET", "NAMES"] and upper[2:] in [["UTF8MB4"], ["UTF8"]]:
        return None
    if upper[0] == "SET":
        index = 1
        while index < len(values):
            name = upper[index].lstrip("@")
            name = re.sub(r"^(?:OLD_|SAVED_)", "", name)
            if name not in VARIABLES or upper[index + 1:index + 2] != ["="] or index + 2 >= len(values):
                raise rejected()
            rhs = values[index + 2]
            if rhs.startswith("'"):
                setting = string(rhs).upper()
                if name == "SQL_MODE" and setting not in {"", "NO_AUTO_VALUE_ON_ZERO"}:
                    raise rejected()
                if name == "TIME_ZONE" and setting != "+00:00":
                    raise rejected()
                if name in {"CHARACTER_SET_CLIENT", "CHARACTER_SET_RESULTS"} and setting not in {"UTF8", "UTF8MB4"}:
                    raise rejected()
            elif rhs not in {"0", "1"}:
                reference = re.sub(r"^(?:OLD_|SAVED_)", "", rhs.lstrip("@").upper())
                if not rhs.startswith("@") or reference not in VARIABLES:
                    raise rejected()
            index += 3
            if index < len(values):
                if values[index] != ",":
                    raise rejected()
                index += 1
                if index == len(values):
                    raise rejected()
        return None
    if upper[0:2] != ["INSERT", "INTO"] or len(values) < 10:
        raise rejected()
    table = column(values[2])
    if table not in copy.SOURCE_TABLES or values[3] != "(":
        raise rejected()
    columns, index = [], 4
    while index < len(values):
        columns.append(column(values[index]))
        index += 1
        if values[index:index + 1] == [")"]:
            index += 1
            break
        if values[index:index + 1] != [","]:
            raise rejected()
        index += 1
    if len(set(columns)) != len(columns) or upper[index:index + 1] != ["VALUES"]:
        raise rejected()
    index += 1
    rows = []
    while index < len(values):
        if values[index] != "(":
            raise rejected()
        index += 1
        row = []
        for _ in columns:
            if index >= len(values):
                raise rejected()
            value = values[index]
            binary = value.upper() == "_BINARY"
            if binary or value.upper() == "_UTF8MB4":
                index += 1
                if index >= len(values) or not values[index].startswith("'"):
                    raise rejected()
                value = values[index]
            if value.startswith("'"):
                value = string(value)
                if binary:
                    value = value.encode("utf8")
            elif value.upper() == "NULL":
                value = None
            elif re.fullmatch("0x[0-9a-fA-F]+", value):
                if len(value) % 2:
                    raise rejected()
                value = bytes.fromhex(value[2:])
            elif re.fullmatch(r"[-+]?\d+", value):
                value = int(value)
            elif re.fullmatch(r"[-+]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][-+]?\d+)?", value):
                value = decimal.Decimal(value)
            else:
                raise rejected()
            row.append(value)
            index += 1
            separator = ")" if len(row) == len(columns) else ","
            if values[index:index + 1] != [separator]:
                raise rejected()
            index += 1
        rows.append(tuple(row))
        if index < len(values):
            if values[index] != "," or index + 1 == len(values):
                raise rejected()
            index += 1
    if not rows:
        raise rejected()
    return table, tuple(columns), rows


def audit(chunks):
    inventory, rows = {}, 0
    for statement in statements(chunks):
        parsed = parse(statement)
        if parsed:
            table, columns, data = parsed
            inventory.setdefault(table, set()).update(columns)
            rows += len(data)
    if not rows or not {"posts", "users", "migrations"} <= set(inventory):
        raise copy.CopyError("Supplied dump must include posts, users and migration data")
    return inventory


def expanded(source, cap=copy.SQL_CAP):
    first = source.read(copy.BLOCK)
    gzip = zlib.decompressobj(31) if first.startswith(b"\x1f\x8b") else None
    total = compressed = 0
    chunk = first
    while chunk:
        compressed += len(chunk)
        if compressed > copy.SQL_CAP:
            raise copy.CopyError("Supplied file input cap exceeded")
        while chunk:
            output = gzip.decompress(chunk, copy.BLOCK) if gzip else chunk
            total += len(output)
            if total > cap:
                raise copy.CopyError("Expanded SQL cap exceeded")
            if gzip and gzip.unused_data:
                raise copy.CopyError("Trailing or concatenated gzip data rejected")
            if output:
                yield output
            chunk = gzip.unconsumed_tail if gzip else b""
        chunk = source.read(copy.BLOCK)
    if gzip and not gzip.eof:
        raise copy.CopyError("Supplied gzip is incomplete")


def seal(source, target, master, output, cap=copy.CIPHER_CAP, sql_cap=copy.SQL_CAP):
    errors = []
    with copy.processes() as children:
        compressed = subprocess.Popen(["gzip", "-c"], stdin=subprocess.PIPE,
                                      stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        children.append(compressed)
        def produce():
            try:
                for chunk in expanded(source, sql_cap):
                    compressed.stdin.write(chunk)
            except Exception:
                errors.append(True)
            finally:
                try:
                    compressed.stdin.close()
                except BrokenPipeError:
                    errors.append(True)
        producer = threading.Thread(target=produce, daemon=True)
        producer.start()
        try:
            manifest = copy.seal_stream(compressed.stdout, target, master, output, children, cap)
            producer.join(5)
            if producer.is_alive() or errors or compressed.wait(timeout=5):
                raise copy.CopyError("Supplied file compression or expansion failed")
            return manifest, copy.authenticate(manifest, master)
        finally:
            if producer.is_alive():
                compressed.kill()
                producer.join(5)


def open_private(path):
    path = Path(path).absolute()
    root = Path(__file__).resolve().parents[1]
    if path.resolve().is_relative_to(root):
        raise copy.CopyError("Sensitive dump must be outside the repository and orb backup")
    try:
        descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    except OSError:
        raise copy.CopyError("Supplied dump could not be opened privately") from None
    try:
        info = os.fstat(descriptor)
        if not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
            raise copy.CopyError("Supplied dump must be an owner-only regular file")
        return os.fdopen(descriptor, "rb")
    except BaseException:
        os.close(descriptor)
        raise


def import_file(path, target, spool_dir, migrate, verify, cap=copy.CIPHER_CAP, sql_cap=copy.SQL_CAP):
    target.validate()
    if copy.shutil.disk_usage(spool_dir).free < cap + copy.RESERVE:
        raise copy.CopyError("Insufficient encrypted-spool reserve")
    try:
        with copy.time_limit(900), open_private(path) as source, copy.tempfile.TemporaryFile(dir=spool_dir) as spool:
            before = os.fstat(source.fileno())
            master = os.urandom(32)
            manifest, tag = seal(source, target, master, spool, cap, sql_cap)
            after = os.fstat(source.fileno())
            if (before.st_size, before.st_mtime_ns, before.st_ctime_ns) != (after.st_size, after.st_mtime_ns, after.st_ctime_ns):
                raise copy.CopyError("Supplied dump changed during encryption")
            copy.restore_spooled(spool, manifest, tag, master, target, migrate, verify, cap, sql_cap, supplied_dump=True)
            return manifest["id"]
    except copy.CopyError:
        raise
    except Exception as error:
        code = " code=" + str(error.args[0]) if error.args and type(error.args[0]) is int else ""
        raise copy.CopyError("Supplied dump import rejected (" + type(error).__name__ + code
                             + "); sensitive details suppressed") from None
