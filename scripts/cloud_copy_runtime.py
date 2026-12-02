"""Single-command Cloud receiver boundary. Synthetic mode never opens a database."""

import base64
import dataclasses
import hashlib
import io
import json
import os
from pathlib import Path
import random
import re
import resource
import secrets
import shutil
import subprocess
import tempfile
import threading
from urllib.parse import unquote, urlparse

import copy_credentials
import copy_preview


ENVIRONMENT = "env-a359fffd-46fd-4433-b29e-e0bd4f7ee17c"
APP_URL = "https://freek-dev-rust-private-blog-checkpoint-rw3phi.laravel.cloud"
DATABASE = "freek_migration_test_cloud"
TARGET_CLUSTER = "db-a35a0020-6b68-4cf9-8516-c3ce3350cc03"
TARGET_SCHEMA = "db-schema-a35a005c-a74a-4429-bf84-8c801c1f313e"
TARGET_HOST = TARGET_CLUSTER + ".eu-central-1.public.db.laravel.cloud"
SOURCE_HOST = "db-a2e4b5ec-f387-449e-a689-09bd199063af.eu-central-1.public.db.laravel.cloud"
PRODUCTION_COPY_ENABLED = False


def runtime_target():
    if (os.environ.get("APP_URL", "").rstrip("/") != APP_URL
            or os.environ.get("BLOG_READONLY_COPY") not in {"1", "true"}):
        raise copy_preview.CopyError("Not the isolated read-only application")
    url = urlparse(os.environ["DATABASE_URL"])
    if (url.scheme != "mysql" or url.path != "/" + DATABASE
            or url.hostname not in {TARGET_HOST, TARGET_CLUSTER + ".eu-central-1.db.laravel.cloud"}
            or url.port not in {None, 3306}
            or not url.username or not url.password or url.fragment):
        raise copy_preview.CopyError("Not the isolated runtime database")
    # The same-cluster canonical proxy has verified TLS; the private alias does not.
    return CloudTarget(DATABASE, unquote(url.username), unquote(url.password), TARGET_HOST, 3306)


@dataclasses.dataclass(frozen=True, repr=False)
class CloudTarget(copy_preview.Database):
    def validate(self):
        copy_preview.identifier(self.database)
        expected = runtime_target()
        if ((self.database, self.host, self.port) != (expected.database, expected.host, expected.port)
                or not isinstance(self.user, str) or not self.user
                or not isinstance(self.password, str) or not self.password):
            raise copy_preview.CopyError("Runtime target identity mismatch")


@dataclasses.dataclass(frozen=True, repr=False)
class CloudSource(copy_preview.Database):
    def validate(self):
        if (self.database != "freek_dev" or self.host != SOURCE_HOST or self.port != 3306
                or not re.fullmatch(r"copy_ro_[a-f0-9]{24}", self.user) or not self.password):
            raise copy_preview.CopyError("Not the exact temporary read-only source identity")


def facts(target):
    filesystems = {}
    for path in [tempfile.gettempdir(), "/dev/shm"]:
        usage = shutil.disk_usage(path)
        filesystems[path] = {"reported_total": usage.total, "reported_free": usage.free}
    cgroup = {}
    for name in ["memory.max", "memory.current", "memory.peak", "memory.swap.max"]:
        path = Path("/sys/fs/cgroup") / name
        if path.exists():
            cgroup[name] = path.read_text().strip()
    binaries = {}
    for name in ["openssl", "mysql", "mysqldump", "mariadb-dump", "gzip"]:
        executable = shutil.which(name)
        if executable:
            result = subprocess.run([executable, "version" if name == "openssl" else "--version"],
                                    capture_output=True, timeout=5)
            lines = (result.stdout or result.stderr).decode().splitlines()
            binaries[name] = {"exit": result.returncode, "version": lines[0] if lines else None,
                              "version_on_stderr": not bool(result.stdout)}
        else:
            binaries[name] = None
    return {"environment": ENVIRONMENT, "target": target.identity(), "filesystems": filesystems,
            "cgroup": cgroup, "binaries": binaries, "peak_rss_kib": resource.getrusage(resource.RUSAGE_SELF).ru_maxrss,
            "ciphertext_cap": copy_preview.CIPHER_CAP, "sql_cap": copy_preview.SQL_CAP,
            "reserve": copy_preview.RESERVE, "df_is_not_pod_quota": True}


def budget_case(target, case, expanded_size, cap=copy_preview.CIPHER_CAP, sql_cap=copy_preview.SQL_CAP):
    if case not in {"near_cap", "over_cap", "high_expansion"}:
        raise copy_preview.CopyError("Unknown budget case")
    master, expected, errors = secrets.token_bytes(32), hashlib.sha256(), []
    thread = None
    with copy_preview.time_limit(180), tempfile.TemporaryFile() as spool:
        try:
            with copy_preview.processes() as children:
                compressed = subprocess.Popen(["gzip", "-c"], stdin=subprocess.PIPE,
                                              stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
                children.append(compressed)

                def produce():
                    try:
                        generator, remaining = random.Random(5729), expanded_size
                        while remaining:
                            size = min(copy_preview.BLOCK, remaining)
                            chunk = b"x" * size if case == "high_expansion" else generator.randbytes(size)
                            compressed.stdin.write(chunk)
                            expected.update(chunk)
                            remaining -= size
                        compressed.stdin.close()
                    except (BrokenPipeError, OSError, ValueError) as error:
                        errors.append(type(error).__name__)

                thread = threading.Thread(target=produce, daemon=True)
                thread.start()
                manifest = copy_preview.seal_stream(compressed.stdout, target, master, spool, children, cap)
                thread.join(5)
                if thread.is_alive() or errors or compressed.wait(timeout=5):
                    raise copy_preview.CopyError("Synthetic producer failed")
        except copy_preview.CopyError as error:
            if case != "over_cap" or str(error) != "Ciphertext cap exceeded":
                raise
            return {"case": case, "result": "rejected", "ciphertext_spool_bytes": spool.tell(),
                    "reason": "ciphertext cap", "expanded_input_bytes": expanded_size}
        finally:
            if thread:
                thread.join(5)
                if thread.is_alive():
                    raise copy_preview.CopyError("Synthetic producer cleanup failed")
        if case == "over_cap":
            raise copy_preview.CopyError("Oversized synthetic stream was accepted")
        spool.seek(0)
        copy_preview.receive(spool, manifest, copy_preview.authenticate(manifest, master), master, target, None, cap)
        digest, size = hashlib.sha256(), 0
        try:
            for chunk in copy_preview.plaintext(spool, master, sql_cap):
                digest.update(chunk)
                size += len(chunk)
        except copy_preview.CopyError as error:
            if case != "high_expansion" or str(error) != "Expanded SQL cap exceeded":
                raise
            return {"case": case, "result": "rejected", "ciphertext_spool_bytes": manifest["size"],
                    "reason": "expanded cap", "expanded_input_bytes": expanded_size,
                    "validated_expanded_bytes": size}
        if case == "high_expansion" or size != expanded_size or digest.digest() != expected.digest():
            raise copy_preview.CopyError("Synthetic budget stream mismatch")
        over = {**manifest, "size": cap + 1}
        spool.seek(0)
        try:
            copy_preview.receive(spool, over, copy_preview.authenticate(over, master), master, target, None, cap)
        except copy_preview.CopyError as error:
            if str(error) != "Transfer metadata rejected":
                raise
        else:
            raise copy_preview.CopyError("Cap-plus-one manifest was accepted")
        return {"case": case, "result": "passed", "ciphertext_spool_bytes": manifest["size"],
                "expanded_bytes": size, "cap_plus_one": "rejected"}


def copy_source(source, target, spool_dir, migrate, verify, cap=copy_preview.CIPHER_CAP,
                sql_cap=copy_preview.SQL_CAP):
    source.validate()
    target.validate()
    if source.identity() == target.identity():
        raise copy_preview.CopyError("Source and target must differ")
    if shutil.disk_usage(spool_dir).free < cap + copy_preview.RESERVE:
        raise copy_preview.CopyError("Insufficient encrypted-spool reserve")
    with copy_preview.time_limit(900), tempfile.TemporaryFile(dir=spool_dir) as spool:
        master = secrets.token_bytes(32)
        manifest, tag = copy_preview.export(source, target, master, spool, cap)
        copy_preview.restore_spooled(spool, manifest, tag, master, target, migrate, verify, cap, sql_cap)
    return {"transfer_id": manifest["id"], "ciphertext_bytes": manifest["size"]}


def migrate_runtime():
    result = subprocess.run(["freek-dev", "migrate", "--force"], stdout=subprocess.DEVNULL,
                            stderr=subprocess.DEVNULL, timeout=120)
    if result.returncode:
        raise copy_preview.CopyError("Rust application migration failed")


def verify_runtime(connection):
    copy_preview.verify_sanitized(connection)
    if copy_preview.query(connection, "SELECT ready FROM rust_copy_preview_state WHERE id=1") != ((0,),):
        raise copy_preview.CopyError("Copy opened before verification")
    if not copy_preview.query(connection, "SELECT id FROM posts WHERE published=TRUE LIMIT 1"):
        raise copy_preview.CopyError("No published content in restored copy")
    for table in ["rust_sessions", "rust_jobs", "rust_failed_jobs", "rust_cache", "rust_cache_locks", "rust_edge_invalidations", "rust_post_image_requests"]:
        if copy_preview.query(connection, "SELECT COUNT(*) FROM " + copy_preview.identifier(table)) != ((0,),):
            raise copy_preview.CopyError("Native executable or authentication state remains")


def probe_runtime(source, target):
    """Inspect metadata and grants only; never dump rows or change either database."""
    result = {}
    databases = [("source", source, True)] if source is not None else []
    databases.append(("target", target, False))
    for label, database, select_only in databases:
        try:
            connection = database.connect()
        except copy_preview.pymysql.MySQLError as error:
            code = error.args[0] if error.args and type(error.args[0]) is int else "unknown"
            original = getattr(error, "original_exception", None)
            cause = "; cause=" + type(original).__name__ if original else ""
            if original and hasattr(original, "verify_code"):
                cause += "; verify_code=" + str(original.verify_code)
            raise copy_preview.CopyError(label + " metadata connection rejected; SQL code=" + str(code) + cause) from None
        with connection as connection:
            cipher = copy_preview.query(connection, "SHOW SESSION STATUS LIKE 'Ssl_cipher'")
            if not cipher or not cipher[0][1]:
                raise copy_preview.CopyError("Database TLS session is absent")
            print(json.dumps({"database_metadata_connection": label, "authenticated": True, "tls": True}), flush=True)
            copy_preview.verify_grants(connection, database.database, select_only)
            names = copy_preview.tables(connection)
            result[label] = {"tls": True, "exact_schema_grants": True, "tables": sorted(names),
                             "unknown_tables": sorted(names - copy_preview.SOURCE_TABLES
                                                      - (set() if select_only else copy_preview.NATIVE_TABLES
                                                         | copy_preview.PROTECTED))}
            if select_only:
                result[label]["estimated_table_bytes"] = int(copy_preview.query(connection,
                    "SELECT COALESCE(SUM(DATA_LENGTH+INDEX_LENGTH),0) FROM information_schema.TABLES "
                    "WHERE TABLE_SCHEMA=DATABASE()")[0][0])
            else:
                result[label]["readiness_guard_present"] = "rust_copy_preview_state" in names
                result[label]["transfer_guard_present"] = "rust_copy_transfers" in names
    return {"non_export_probe": result, "database_writes": 0, "row_exports": 0}


def run(envelope):
    payload = copy_credentials.unseal(envelope, os.environ["APP_KEY"])
    if (payload.get("environment") != ENVIRONMENT or payload.get("app_url") != APP_URL
            or payload.get("mode") not in {"facts", "synthetic", "budget", "probe", "copy"}):
        raise copy_preview.CopyError("Receiver envelope context rejected")
    target = runtime_target()
    if payload["mode"] == "facts":
        return facts(target)
    if payload["mode"] == "probe":
        source = CloudSource(**payload["source"]) if "source" in payload else None
        if source is not None:
            source.validate()
        if "target_credentials" in payload:
            credentials = payload["target_credentials"]
            if not isinstance(credentials, dict) or set(credentials) != {"user", "password"}:
                raise copy_preview.CopyError("Target probe credential fields rejected")
            print(json.dumps({"target_credential_comparison": {
                "username_matches_injected": credentials["user"] == target.user,
                "password_matches_injected": credentials["password"] == target.password}}), flush=True)
            target = dataclasses.replace(target, **credentials)
            target.validate()
        return probe_runtime(source, target)
    if payload["mode"] == "copy":
        if not PRODUCTION_COPY_ENABLED:
            raise copy_preview.CopyError("Production copy execution is disabled")
        source = CloudSource(**payload["source"])
        source.validate()
        return copy_source(source, target, tempfile.gettempdir(), migrate_runtime, verify_runtime)
    if payload["mode"] == "budget":
        if shutil.disk_usage(tempfile.gettempdir()).free < copy_preview.CIPHER_CAP + copy_preview.RESERVE:
            raise copy_preview.CopyError("Insufficient encrypted-spool reserve")
        cases = [budget_case(target, "near_cap", copy_preview.CIPHER_CAP - copy_preview.BLOCK),
                 budget_case(target, "over_cap", copy_preview.CIPHER_CAP + copy_preview.BLOCK),
                 budget_case(target, "high_expansion", copy_preview.SQL_CAP + copy_preview.BLOCK)]
        result = facts(target)
        result.update({"budget_cases": cases, "database_connections": 0, "database_writes": 0,
                       "maximum_simultaneous_ciphertext_spools": 1, "plaintext_files": 0,
                       "documented_budget_bytes_conservative": 256000000,
                       "spool_plus_reserve_bytes": copy_preview.CIPHER_CAP + copy_preview.RESERVE})
        return result
    if payload.get("target") != target.identity():
        raise copy_preview.CopyError("Receiver destination mismatch")
    master = base64.b64decode(payload["master"], validate=True)
    tag = base64.b64decode(payload["tag"], validate=True)
    ciphertext = base64.b64decode(payload["ciphertext"], validate=True)
    if len(ciphertext) > 1024 * 1024:
        raise copy_preview.CopyError("Synthetic input exceeds limit")
    with copy_preview.time_limit(60), tempfile.TemporaryFile() as spool:
        copy_preview.receive(io.BytesIO(ciphertext), payload["manifest"], tag, master, target, spool)
        digest, size = hashlib.sha256(), 0
        for chunk in copy_preview.plaintext(spool, master):
            digest.update(chunk)
            size += len(chunk)
        if digest.hexdigest() != payload["sql_sha256"] or size != payload["sql_size"]:
            raise copy_preview.CopyError("Synthetic stream mismatch")
    result = facts(target)
    result.update({"synthetic_receiver": "passed", "expanded_bytes": size,
                   "database_connections": 0, "database_writes": 0})
    return result


def main(envelope):
    try:
        print(json.dumps(run(envelope), sort_keys=True))
    except Exception as error:
        reason = str(error) if isinstance(error, copy_preview.CopyError) else type(error).__name__
        if isinstance(error, copy_preview.pymysql.MySQLError) and error.args and type(error.args[0]) is int:
            reason += " code=" + str(error.args[0])
            original = getattr(error, "original_exception", None)
            if original:
                reason += " cause=" + type(original).__name__
        raise SystemExit("Cloud receiver rejected the command (" + reason
                         + "); no credential details logged") from None
