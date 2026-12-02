"""Local-only production-copy rehearsal. No Cloud or production adapter is enabled."""

import base64
import contextlib
import dataclasses
import hashlib
import hmac
import json
import os
import re
import secrets
import shutil
import signal
import ssl
import subprocess
import tempfile
import time
import uuid
import zlib

import pymysql


BLOCK = 64 * 1024
CIPHER_CAP = 64 * 1024 * 1024
SQL_CAP = 512 * 1024 * 1024
RESERVE = 128 * 1024 * 1024
CONTEXT = b"freek-copy-dump-v1\0"
PROTECTED = {"rust_copy_preview_state", "rust_copy_transfers"}
SOURCE_TABLES = set("""
action_events ads cache cache_locks failed_jobs job_batches jobs links login_attempts media migrations
monitored_feeds monitored_scheduled_task_log_items monitored_scheduled_tasks
newsletter_campaigns newsletter_testimonials old_campaigns password_reset_tokens password_resets
personal_access_tokens posts redirects response_cache seen_feed_items sessions
site_search_configs site_search_documents taggables tags talks users videos webhook_calls
""".split())
NATIVE_TABLES = set("""
rust_cache rust_cache_locks rust_jobs rust_failed_jobs rust_job_batches rust_job_batch_jobs
rust_edge_invalidations rust_post_image_requests
rust_sessions rust_monitored_scheduled_tasks rust_monitored_scheduled_task_log_items
suspicious_login_attempts suspicious_login_attempts_v1 site_search_pages site_search_terms
site_search_metadata site_search_fulltext
""".split())
CLEAR = (SOURCE_TABLES | NATIVE_TABLES) - set("""
ads links media migrations monitored_feeds newsletter_campaigns newsletter_testimonials
posts redirects seen_feed_items site_search_configs taggables tags talks users videos
""".split())


class CopyError(RuntimeError):
    """Messages contain no SQL, credentials or copied values."""


class TLSConnection(pymysql.connections.Connection):
    def _request_authentication(self):
        # PyMySQL 1.1.2 otherwise falls back to cleartext when the peer omits SSL.
        if not self.server_capabilities & pymysql.constants.CLIENT.SSL:
            raise CopyError("Remote database refused TLS")
        super()._request_authentication()


def identifier(value):
    if not re.fullmatch(r"[a-z][a-z0-9_]{0,63}", value):
        raise CopyError("Invalid database identifier")
    return "`" + value + "`"


@dataclasses.dataclass(frozen=True, repr=False)
class Database:
    database: str
    user: str
    password: str
    host: str = "127.0.0.1"
    port: int = 3306

    def validate(self):
        identifier(self.database)
        if self.host != "127.0.0.1" or not self.database.startswith("freek_migration_test_"):
            raise CopyError("Only loopback disposable databases are enabled")

    def identity(self):
        self.validate()
        return f"{self.host}:{self.port}/{self.database}"

    def connect(self):
        self.validate()
        connection = TLSConnection if self.host != "127.0.0.1" else pymysql.connect
        return connection(host=self.host, port=self.port, user=self.user,
                          password=self.password, database=self.database,
                          autocommit=True, connect_timeout=5, read_timeout=30,
                          write_timeout=30, local_infile=False, charset="utf8mb4",
                          ssl=ssl.create_default_context() if self.host != "127.0.0.1" else None)


def query(connection, sql, parameters=None):
    with connection.cursor() as cursor:
        cursor.execute(sql, parameters)
        return cursor.fetchall()


def tables(connection, database=None):
    database = database or query(connection, "SELECT DATABASE()")[0][0]
    rows = query(connection, "SELECT TABLE_NAME,TABLE_TYPE,ENGINE FROM information_schema.TABLES "
                 "WHERE TABLE_SCHEMA=%s", (database,))
    if any(kind != "BASE TABLE" or engine != "InnoDB" for _, kind, engine in rows):
        raise CopyError("Only transactional base tables are supported")
    for catalog, field in [("TRIGGERS", "TRIGGER_SCHEMA"), ("EVENTS", "EVENT_SCHEMA"),
                           ("ROUTINES", "ROUTINE_SCHEMA")]:
        if query(connection, f"SELECT COUNT(*) FROM information_schema.{catalog} WHERE {field}=%s", (database,))[0][0]:
            raise CopyError("Executable schema objects require separate review")
    return {name for name, _, _ in rows}


def verify_grants(connection, database, select_only):
    allowed = {"SELECT"} if select_only else {
        "SELECT", "INSERT", "UPDATE", "DELETE", "CREATE", "DROP", "REFERENCES", "INDEX",
        "ALTER", "CREATE TEMPORARY TABLES", "LOCK TABLES", "EXECUTE", "CREATE VIEW",
        "SHOW VIEW", "CREATE ROUTINE", "ALTER ROUTINE", "EVENT", "TRIGGER", "ALL PRIVILEGES",
    }
    found = False
    for (grant,) in query(connection, "SHOW GRANTS FOR CURRENT_USER"):
        if "WITH GRANT OPTION" in grant:
            raise CopyError("Grant option is forbidden")
        if grant.startswith("GRANT USAGE ON *.* TO "):
            continue
        match = re.match(r"GRANT (.+?) ON `([^`]+)`\.\* TO ", grant)
        if not match or match[2] != database.replace("_", "\\_"):
            raise CopyError("Account has grants outside its exact database")
        if not set(match[1].split(", ")) <= allowed:
            raise CopyError("Unexpected database privileges")
        found = True
    if not found:
        raise CopyError("Required database grant is absent")


class LocalAccounts:
    """One local operator connection owns creation, revocation and exact-user checks."""

    def __init__(self, admin, source):
        source.validate()
        self.admin, self.source = admin, source
        # A loopback Docker port reaches MySQL from the bridge, not 127.0.0.1.
        self.account_host = (source.host if admin.unix_socket else
                             query(admin, "SELECT SUBSTRING_INDEX(USER(),'@',-1)")[0][0])

    def exists(self, user):
        return bool(query(self.admin, "SELECT 1 FROM mysql.user WHERE User=%s AND Host=%s",
                          (user, self.account_host)))

    @contextlib.contextmanager
    def reader(self):
        names = tables(self.admin, self.source.database)
        if not {"posts", "users", "migrations"} <= names or not names <= SOURCE_TABLES:
            raise CopyError("Source schema inventory requires review")
        user = "copy_ro_" + secrets.token_hex(12)
        password = secrets.token_urlsafe(32)
        if self.exists(user):
            raise CopyError("Refusing a pre-existing account")
        created = False
        reader = dataclasses.replace(self.source, user=user, password=password)
        try:
            query(self.admin, "CREATE USER %s@%s IDENTIFIED BY %s", (user, self.account_host, password))
            created = True
            # MySQL interprets underscores in database grants as wildcards unless escaped.
            schema = "`" + reader.database.replace("_", "\\_") + "`"
            query(self.admin, f"GRANT SELECT ON {schema}.* TO %s@%s", (user, self.account_host))
            with reader.connect() as connection:
                if query(connection, "SELECT CURRENT_USER()")[0][0] != f"{user}@{self.account_host}":
                    raise CopyError("Unexpected source account identity")
                verify_grants(connection, reader.database, select_only=True)
            yield reader
        finally:
            if created:
                query(self.admin, "DROP USER IF EXISTS %s@%s", (user, self.account_host))
                if self.exists(user):
                    raise CopyError("Exact temporary account deletion could not be verified")


@contextlib.contextmanager
def time_limit(seconds):
    def expired(*_):
        raise CopyError("Copy deadline exceeded")
    previous = signal.signal(signal.SIGALRM, expired)
    termination = signal.signal(signal.SIGTERM, expired)
    started = time.monotonic()
    timer = signal.getitimer(signal.ITIMER_REAL)
    signal.setitimer(signal.ITIMER_REAL, min(seconds, timer[0]) if timer[0] else seconds)
    try:
        yield
    finally:
        signal.setitimer(signal.ITIMER_REAL, max(0, timer[0] - (time.monotonic() - started)), timer[1])
        signal.signal(signal.SIGALRM, previous)
        signal.signal(signal.SIGTERM, termination)


@contextlib.contextmanager
def processes():
    children = []
    try:
        yield children
    finally:
        for child in children:
            if child.poll() is None:
                child.kill()
        for child in children:
            child.wait(timeout=5)
            for pipe in (child.stdin, child.stdout, child.stderr):
                if pipe:
                    pipe.close()


def openssl(children, master, source, decrypt=False):
    fd = os.memfd_create("copy-key", os.MFD_CLOEXEC)
    try:
        os.fchmod(fd, 0o600)
        os.write(fd, base64.b64encode(master) + b"\n")
        os.lseek(fd, 0, os.SEEK_SET)
        command = ["openssl", "enc", "-aes-256-cbc", "-pbkdf2", "-iter", "200000",
                   "-pass", f"fd:{fd}"]
        if decrypt:
            command.append("-d")
        child = subprocess.Popen(command, stdin=source, stdout=subprocess.PIPE,
                                 stderr=subprocess.DEVNULL, pass_fds=(fd,))
        children.append(child)
        return child
    finally:
        os.close(fd)


def canonical(manifest):
    return json.dumps(manifest, sort_keys=True, separators=(",", ":")).encode()


def authenticate(manifest, master):
    key = hmac.digest(master, CONTEXT + b"authentication", "sha256")
    return hmac.digest(key, CONTEXT + canonical(manifest), "sha256")


def unexpired(manifest):
    if not time.time() < manifest["expires"] <= time.time() + 900:
        raise CopyError("Transfer expired")


def seal_stream(source, target, master, output, children, cap=CIPHER_CAP):
    if not 0 < cap <= CIPHER_CAP:
        raise CopyError("Invalid ciphertext cap")
    encrypted = openssl(children, master, source)
    digest, size = hashlib.sha256(), 0
    while chunk := encrypted.stdout.read(BLOCK):
        size += len(chunk)
        if size > cap:
            raise CopyError("Ciphertext cap exceeded")
        output.write(chunk)
        digest.update(chunk)
    if encrypted.wait(timeout=5):
        raise CopyError("Encryption failed")
    return {"version": 1, "format": "gzip-aes256cbc-etm", "target": target.identity(),
            "id": str(uuid.uuid4()), "expires": int(time.time()) + 900,
            "size": size, "sha256": digest.hexdigest()}


@time_limit(900)
def export(reader, target, master, output, cap=CIPHER_CAP):
    if reader.identity() == target.identity():
        raise CopyError("Source and target must differ")
    with reader.connect() as connection:
        verify_grants(connection, reader.database, select_only=True)
        names = tables(connection)
        if not {"posts", "users", "migrations"} <= names or not names <= SOURCE_TABLES:
            raise CopyError("Source schema inventory requires review")
    with processes() as children:
        executable = shutil.which("mariadb-dump") or shutil.which("mysqldump")
        command = [executable, "--single-transaction", "--quick", "--skip-lock-tables",
                   "--skip-add-locks", "--skip-triggers", "--no-tablespaces", "--skip-comments",
                   "--hex-blob", "--default-character-set=utf8mb4", "--protocol=TCP",
                   "--host", reader.host, "--port", str(reader.port),
                   "--user", reader.user, reader.database, *sorted(names)]
        if "MariaDB" not in subprocess.check_output([executable, "--version"], text=True):
            command.insert(1, "--set-gtid-purged=OFF")
            if reader.host != "127.0.0.1":
                command.insert(1, "--ssl-mode=VERIFY_IDENTITY")
        elif reader.host != "127.0.0.1":
            command.insert(1, "--ssl-verify-server-cert")
        if reader.host != "127.0.0.1":
            command.insert(1, "--ssl-ca=/etc/ssl/certs/ca-certificates.crt")
        dump = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                env={**os.environ, "MYSQL_PWD": reader.password})
        children.append(dump)
        compressed = subprocess.Popen(["gzip", "-c"], stdin=dump.stdout,
                                      stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        children.append(compressed)
        dump.stdout.close()
        manifest = seal_stream(compressed.stdout, target, master, output, children, cap)
        if compressed.wait(timeout=5) or dump.wait(timeout=5):
            raise CopyError("Source export failed")
        return manifest, authenticate(manifest, master)


def receive(stream, manifest, tag, master, target, output, cap=CIPHER_CAP):
    target.validate()
    if not 0 < cap <= CIPHER_CAP:
        raise CopyError("Invalid ciphertext cap")
    if len(master) != 32 or len(canonical(manifest)) > 16384:
        raise CopyError("Invalid transfer metadata")
    if not hmac.compare_digest(tag, authenticate(manifest, master)):
        raise CopyError("Transfer authentication failed")
    if (set(manifest) != {"version", "format", "target", "id", "expires", "size", "sha256"}
            or manifest["version"] != 1 or manifest["format"] != "gzip-aes256cbc-etm"
            or manifest["target"] != target.identity()
            or type(manifest["expires"]) is not int
            or type(manifest["size"]) is not int or not 32 <= manifest["size"] <= cap
            or not isinstance(manifest["sha256"], str)
            or not re.fullmatch("[a-f0-9]{64}", manifest["sha256"])):
        raise CopyError("Transfer metadata rejected")
    unexpired(manifest)
    try:
        valid_id = str(uuid.UUID(manifest["id"])) == manifest["id"]
    except (ValueError, TypeError, AttributeError):
        valid_id = False
    if not valid_id:
        raise CopyError("Invalid transfer identifier")
    size, digest = 0, hashlib.sha256()
    while chunk := stream.read(BLOCK):
        size += len(chunk)
        if size > cap or size > manifest["size"]:
            raise CopyError("Ciphertext cap exceeded")
        if output is not None:
            output.write(chunk)
        digest.update(chunk)
    if size != manifest["size"] or digest.hexdigest() != manifest["sha256"]:
        raise CopyError("Ciphertext digest or size mismatch")
    unexpired(manifest)
    if output is not None:
        output.flush()


def plaintext(ciphertext, master, sql_cap=SQL_CAP):
    if not 0 < sql_cap <= SQL_CAP:
        raise CopyError("Invalid expanded SQL cap")
    ciphertext.seek(0)
    with processes() as children:
        decrypted = openssl(children, master, ciphertext, decrypt=True)
        gzip = zlib.decompressobj(31)
        size = 0
        while chunk := decrypted.stdout.read(BLOCK):
            while chunk:
                expanded = gzip.decompress(chunk, BLOCK)
                size += len(expanded)
                if size > sql_cap:
                    raise CopyError("Expanded SQL cap exceeded")
                if gzip.unused_data:
                    raise CopyError("Trailing or concatenated gzip data rejected")
                if expanded:
                    yield expanded
                chunk = gzip.unconsumed_tail
        if decrypted.wait(timeout=5) or not gzip.eof:
            raise CopyError("Complete decrypt and gzip validation failed")


def sanitized(connection):
    names = tables(connection)
    if not names <= SOURCE_TABLES | NATIVE_TABLES | PROTECTED:
        raise CopyError("Copy schema inventory requires review")
    for name in sorted(CLEAR & names):
        query(connection, "DELETE FROM " + identifier(name))
    query(connection, "DELETE FROM links WHERE status <> 'approved'")
    query(connection, "DELETE FROM newsletter_testimonials WHERE is_active = FALSE")
    query(connection, "UPDATE users SET name=CASE WHEN "
          "EXISTS (SELECT 1 FROM posts WHERE submitted_by_user_id=users.id AND published=TRUE AND archived=FALSE) OR "
          "EXISTS (SELECT 1 FROM links WHERE user_id=users.id AND status='approved') "
          "THEN name ELSE CONCAT('Preview reader ',id) END, "
          "email=CONCAT('copy-user-',id,'@example.invalid'), "
          "password=CONCAT('copy-disabled:',HEX(RANDOM_BYTES(32))), remember_token=NULL, "
          "admin=FALSE, email_verified_at=NULL, twitter_handle=NULL")
    query(connection, "UPDATE posts SET preview_secret=HEX(RANDOM_BYTES(32))")
    query(connection, "UPDATE posts SET title=CONCAT('Unpublished preview ',id), "
          "slug=CONCAT('unpublished-',id), text=NULL, html=NULL, embedding=NULL, external_url=NULL, "
          "shared_tweet_text=NULL, shared_tweet_author=NULL, shared_tweet_url=NULL WHERE published=FALSE")
    verify_sanitized(connection)


def verify_sanitized(connection):
    names = tables(connection)
    if not names <= SOURCE_TABLES | NATIVE_TABLES | PROTECTED:
        raise CopyError("Copy schema inventory requires review")
    for name in sorted(CLEAR & names):
        if query(connection, "SELECT COUNT(*) FROM " + identifier(name))[0][0]:
            raise CopyError("Executable or authentication state remains")
    checks = [
        "SELECT COUNT(*) FROM users WHERE password NOT LIKE 'copy-disabled:%' OR "
        "LENGTH(password)<>78 OR remember_token IS NOT NULL OR admin<>FALSE OR "
        "email<>CONCAT('copy-user-',id,'@example.invalid') OR email_verified_at IS NOT NULL OR twitter_handle IS NOT NULL",
        "SELECT COUNT(*) FROM users WHERE name<>CONCAT('Preview reader ',id) AND "
        "NOT EXISTS (SELECT 1 FROM posts WHERE submitted_by_user_id=users.id AND published=TRUE AND archived=FALSE) AND "
        "NOT EXISTS (SELECT 1 FROM links WHERE user_id=users.id AND status='approved')",
        "SELECT COUNT(*) FROM posts WHERE preview_secret NOT REGEXP '^[A-F0-9]{64}$'",
        "SELECT COUNT(*) FROM posts WHERE published=FALSE AND (text IS NOT NULL OR html IS NOT NULL OR embedding IS NOT NULL)",
        "SELECT COUNT(*) FROM links WHERE status<>'approved'",
        "SELECT COUNT(*) FROM newsletter_testimonials WHERE is_active=FALSE",
    ]
    if any(query(connection, sql)[0][0] for sql in checks):
        raise CopyError("Copy sanitation verification failed")


@time_limit(900)
def restore(stream, manifest, tag, master, target, spool_dir, migrate, verify,
            cap=CIPHER_CAP, sql_cap=SQL_CAP):
    target.validate()
    if shutil.disk_usage(spool_dir).free < cap + RESERVE:
        raise CopyError("Insufficient encrypted-spool reserve")
    # Anonymous ciphertext only. Neither SQL nor keys are persisted to a file.
    with tempfile.TemporaryFile(dir=spool_dir) as ciphertext:
        receive(stream, manifest, tag, master, target, ciphertext, cap)
        restore_spooled(ciphertext, manifest, tag, master, target, migrate, verify, cap, sql_cap)


def restore_spooled(ciphertext, manifest, tag, master, target, migrate, verify,
                    cap=CIPHER_CAP, sql_cap=SQL_CAP, supplied_dump=False):
    ciphertext.seek(0)
    receive(ciphertext, manifest, tag, master, target, None, cap)
    if supplied_dump:
        import dump_file
        inventory = dump_file.audit(plaintext(ciphertext, master, sql_cap))
    else:
        for _ in plaintext(ciphertext, master, sql_cap):
            pass
    unexpired(manifest)
    with target.connect() as connection:
        if query(connection, "SELECT DATABASE(),@@port")[0] != (target.database, target.port):
            raise CopyError("Connected target identity mismatch")
        verify_grants(connection, target.database, select_only=False)
        target_tables = tables(connection)
        if not target_tables <= SOURCE_TABLES | NATIVE_TABLES | PROTECTED:
            raise CopyError("Target schema inventory requires review")
        if supplied_dump:
            if not set(inventory) <= target_tables:
                raise CopyError("Supplied dump contains tables absent from the audited target")
            for table, columns in inventory.items():
                known = {row[0] for row in query(connection, "SHOW COLUMNS FROM " + identifier(table))}
                if not columns <= known:
                    raise CopyError("Supplied dump columns differ from the audited target")
        lock = "freek-copy:" + hashlib.sha256(target.identity().encode()).hexdigest()[:40]
        if query(connection, "SELECT GET_LOCK(%s,0)", (lock,))[0][0] != 1:
            raise CopyError("Another restore owns this target")
        try:
            connection.begin()
            if len(query(connection, "SELECT ready FROM rust_copy_preview_state WHERE id=1 FOR UPDATE")) != 1:
                raise CopyError("Readiness guard is missing")
            unexpired(manifest)
            query(connection, "INSERT INTO rust_copy_transfers (id) VALUES (%s)", (manifest["id"],))
            query(connection, "UPDATE rust_copy_preview_state SET ready=FALSE WHERE id=1")
            connection.commit()
            if supplied_dump:
                query(connection, "SET SESSION FOREIGN_KEY_CHECKS=0")
                query(connection, "SET SESSION time_zone='+00:00'")
                query(connection, "SET SESSION sql_mode='NO_AUTO_VALUE_ON_ZERO,STRICT_ALL_TABLES'")
                connection.begin()
                for table in sorted(target_tables & SOURCE_TABLES):
                    query(connection, "DELETE FROM " + identifier(table))
                for statement in dump_file.statements(plaintext(ciphertext, master, sql_cap)):
                    parsed = dump_file.parse(statement)
                    if parsed:
                        table, columns, rows = parsed
                        # Only identifiers checked against target metadata enter this SQL.
                        names = ",".join("`" + column + "`" for column in columns)
                        sql = "INSERT INTO " + identifier(table) + " (" + names + ") VALUES (" + ",".join(["%s"] * len(columns)) + ")"
                        with connection.cursor() as cursor:
                            cursor.executemany(sql, rows)
            else:
                with processes() as children:
                    command = ["mysql", "--protocol=TCP", "--host", target.host, "--port", str(target.port),
                               "--user", target.user, "--binary-mode", "--local-infile=0", "--skip-reconnect",
                               "--connect-timeout=5", target.database]
                    if target.host != "127.0.0.1":
                        command.insert(1, "--ssl-mode=VERIFY_IDENTITY")
                        command.insert(1, "--ssl-ca=/etc/ssl/certs/ca-certificates.crt")
                    importer = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
                                                stderr=subprocess.DEVNULL,
                                                env={**os.environ, "MYSQL_PWD": target.password})
                    children.append(importer)
                    for chunk in plaintext(ciphertext, master, sql_cap):
                        importer.stdin.write(chunk)
                    importer.stdin.close()
                    if importer.wait(timeout=30):
                        raise CopyError("Target import failed")
            sanitized(connection)
            if supplied_dump:
                connection.commit()
            migrate()
            verify_sanitized(connection)
            verify(connection)
            unexpired(manifest)
            if query(connection, "SELECT ready FROM rust_copy_preview_state WHERE id=1")[0] != (0,):
                raise CopyError("Readiness changed before verification")
            query(connection, "UPDATE rust_copy_preview_state SET ready=TRUE WHERE id=1")
        finally:
            connection.rollback()
            query(connection, "SELECT RELEASE_LOCK(%s)", (lock,))


def copy(accounts, target, spool_dir, migrate, verify, cap=CIPHER_CAP):
    target.validate()
    if target.identity() == accounts.source.identity():
        raise CopyError("Source and target must differ")
    if shutil.disk_usage(spool_dir).free < 2 * cap + RESERVE:
        raise CopyError("Insufficient encrypted-spool reserve")
    with time_limit(900), tempfile.TemporaryFile(dir=spool_dir) as encrypted:
        master = secrets.token_bytes(32)
        with accounts.reader() as reader:
            manifest, tag = export(reader, target, master, encrypted, cap)
        encrypted.seek(0)
        restore(encrypted, manifest, tag, master, target, spool_dir, migrate, verify, cap)
    return manifest["id"]
