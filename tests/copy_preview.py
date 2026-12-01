"""Opt-in loopback-only copy rehearsal against original source DDL and the real app."""

import contextlib
import dataclasses
import gzip
import hashlib
import importlib.util
import io
import os
from pathlib import Path
import secrets
import subprocess
import sys
import threading
import time
import unittest
from unittest.mock import patch

import pymysql


ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
spec = importlib.util.spec_from_file_location("copy_preview", ROOT / "scripts/copy_preview.py")
copy = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = copy
spec.loader.exec_module(copy)
import cloud_copy_runtime as cloud
SPOOL = ROOT / ".amp/in/orb-backup"


@unittest.skipUnless(os.environ.get("BLOG_LOCAL_COPY_TESTS") == "1", "explicit disposable test opt-in required")
class LocalCopyTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tcp = os.environ.get("BLOG_COPY_TEST_TCP") == "1"
        cls.admin = pymysql.connect(**({"host": "127.0.0.1"} if cls.tcp else {
            "unix_socket": "/run/mysqld/mysqld.sock"}), user="root", autocommit=True)
        cls.prefix = "freek_migration_test_copy_" + secrets.token_hex(5)
        cls.user = "copy_test_" + secrets.token_hex(8)
        cls.password = secrets.token_urlsafe(32)
        cls.source = copy.Database(cls.prefix + "_source", cls.user, cls.password)
        cls.target = dataclasses.replace(cls.source, database=cls.prefix + "_target",
                                         user="copy_test_" + secrets.token_hex(8))
        cls.accounts = copy.LocalAccounts(cls.admin, cls.source)
        cls.account_host = cls.accounts.account_host
        copy.query(cls.admin, "CREATE USER %s@%s IDENTIFIED BY %s", (cls.user, cls.account_host, cls.password))
        cls.addClassCleanup(cls.cleanup)
        copy.query(cls.admin, "CREATE USER %s@%s IDENTIFIED BY %s", (cls.target.user, cls.account_host, cls.password))
        for database in (cls.source, cls.target):
            copy.query(cls.admin, "CREATE DATABASE " + copy.identifier(database.database))
            schema = "`" + database.database.replace("_", "\\_") + "`"
            copy.query(cls.admin, f"GRANT ALL ON {schema}.* TO %s@%s", (database.user, cls.account_host))
        cls.fixture(cls.source)
        with cls.source.connect() as connection:
            for sql in [
                "INSERT INTO users (id,name,email,password,remember_token,admin,twitter_handle,email_verified_at) VALUES (71,'Private name','private@example.invalid','private-hash','private-token',TRUE,'private-handle',NOW())",
                "INSERT INTO posts (id,title,slug,text,html,published,preview_secret,submitted_by_user_id) VALUES (81,'Public title','public-title','Public markdown','<p>Public body</p>',TRUE,'private-preview',71),(82,'Draft title','draft-title','Private markdown','Private HTML',FALSE,'draft-preview',71)",
                "INSERT INTO links (id,user_id,title,slug,url,status) VALUES (91,71,'Approved link','approved','https://example.invalid/public','approved'),(92,71,'Pending secret','pending','https://example.invalid/private','pending')",
                "INSERT INTO newsletter_testimonials (id,author_name,text,is_active) VALUES (101,'Public author','Public testimonial',TRUE),(102,'Private author','Private testimonial',FALSE)",
                "INSERT INTO sessions VALUES ('php-session',71,'127.0.0.1','fixture','private-session',1)",
                "INSERT INTO cache VALUES ('php-cache','private-cache',9999999999)",
                "INSERT INTO password_reset_tokens VALUES ('private@example.invalid','private-reset',NOW())",
                "INSERT INTO personal_access_tokens (tokenable_type,tokenable_id,name,token) VALUES ('App\\\\Models\\\\User',71,'private-token','private-api-token')",
                "INSERT INTO failed_jobs (uuid,connection,queue,payload,exception) VALUES ('php-failed','database','default','private-payload','private-exception')",
            ]:
                copy.query(connection, sql)
        cls.master = secrets.token_bytes(32)
        output = io.BytesIO()
        with cls.accounts.reader() as reader:
            cls.manifest, cls.tag = copy.export(reader, cls.target, cls.master, output)
        cls.ciphertext = output.getvalue()

    @classmethod
    def cleanup(cls):
        for database in (cls.source, cls.target):
            copy.query(cls.admin, "DROP DATABASE IF EXISTS " + copy.identifier(database.database))
            copy.query(cls.admin, "DROP USER IF EXISTS %s@%s", (database.user, cls.account_host))
        cls.admin.close()

    @classmethod
    def fixture(cls, database):
        for path in (ROOT / "database/source/mysql-schema.sql", ROOT / "tests/fixtures/mysql-source-additions.sql"):
            with path.open("rb") as source:
                subprocess.run(["mysql", "--user=root", *(["--protocol=TCP", "--host=127.0.0.1"] if cls.tcp else []),
                                database.database], stdin=source,
                               stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, check=True)

    @classmethod
    def migrate(cls):
        driver = "mysql" if cls.tcp else "mariadb"
        environment = {**os.environ, "APP_ENV": "testing", "APP_DEBUG": "false",
                       "APP_KEY": "base64:" + "eHh4" * 10 + "eHg=", "APP_URL": "http://localhost",
                       "DATABASE_URL": f"{driver}://{cls.target.user}:{cls.password}@127.0.0.1/{cls.target.database}",
                       "DB_CONNECTION": "mysql", "BLOG_READONLY_COPY": "true", "MAIL_MAILER": "log"}
        result = subprocess.run([str(ROOT / "target/debug/freek-dev"), "migrate", "--force"],
                                env=environment, cwd=ROOT, stdout=subprocess.PIPE,
                                stderr=subprocess.PIPE, timeout=60)
        if result.returncode:
            raise AssertionError("Real application migration failed: " + result.stderr.decode())

    def setUp(self):
        copy.query(self.admin, "DROP DATABASE " + copy.identifier(self.target.database))
        copy.query(self.admin, "CREATE DATABASE " + copy.identifier(self.target.database))
        self.fixture(self.target)
        self.migrate()
        with self.target.connect() as connection:
            copy.query(connection, "UPDATE rust_copy_preview_state SET ready=TRUE")
            copy.query(connection, "INSERT INTO users (id,name,email,password) VALUES (1,'Target sentinel','target@example.invalid','target-hash')")
            copy.query(connection, "INSERT INTO rust_jobs (queue,payload,attempts,available_at,created_at) VALUES ('default','private-job',0,NOW(),NOW())")
            copy.query(connection, "INSERT INTO rust_sessions (id,payload,last_activity) VALUES ('native-session','private-native-session',NOW())")

    def ready(self):
        with self.target.connect() as connection:
            return copy.query(connection, "SELECT ready FROM rust_copy_preview_state WHERE id=1")

    def unchanged(self):
        self.assertEqual(self.ready(), ((1,),))
        with self.target.connect() as connection:
            self.assertEqual(copy.query(connection, "SELECT name FROM users"), (("Target sentinel",),))
            self.assertEqual(copy.query(connection, "SELECT COUNT(*) FROM rust_copy_transfers"), ((0,),))

    def restore(self, ciphertext=None, manifest=None, tag=None, migrate=None, verify=None, **kwargs):
        copy.restore(io.BytesIO(self.ciphertext if ciphertext is None else ciphertext),
                     self.manifest if manifest is None else manifest, self.tag if tag is None else tag,
                     self.master, self.target, SPOOL, self.migrate if migrate is None else migrate,
                     (lambda _: None) if verify is None else verify, **kwargs)

    def envelope(self, compressed):
        with copy.processes() as children:
            output = io.BytesIO()
            with copy.tempfile.TemporaryFile(dir=SPOOL) as input:
                input.write(compressed)
                input.seek(0)
                manifest = copy.seal_stream(input, self.target, self.master, output, children)
        return output.getvalue(), manifest, copy.authenticate(manifest, self.master)

    def test_success_preserves_public_relationships_cleans_secrets_and_replay_is_refused(self):
        def check_closed():
            self.assertEqual(self.ready(), ((0,),))
            self.migrate()
            self.assertEqual(self.ready(), ((0,),))

        def verify(connection):
            self.assertEqual(self.ready(), ((0,),))
            self.assertEqual(copy.query(connection, "SELECT title,html,submitted_by_user_id FROM posts WHERE id=81"),
                             (("Public title", "<p>Public body</p>", 71),))
            self.assertEqual(copy.query(connection, "SELECT name,email,admin,remember_token,twitter_handle FROM users"),
                             (("Preview reader 71", "copy-user-71@example.invalid", 0, None, None),))
            self.assertEqual(copy.query(connection, "SELECT title,text,html FROM posts WHERE id=82"),
                             (("Unpublished preview 82", None, None),))
            self.assertEqual(copy.query(connection, "SELECT id FROM links"), ((91,),))
            self.assertEqual(copy.query(connection, "SELECT id FROM newsletter_testimonials"), ((101,),))
            for name in ("sessions", "rust_sessions", "rust_jobs", "failed_jobs", "cache", "personal_access_tokens", "password_reset_tokens"):
                self.assertEqual(copy.query(connection, "SELECT COUNT(*) FROM " + copy.identifier(name)), ((0,),))

        self.restore(migrate=check_closed, verify=verify, cap=len(self.ciphertext))
        self.assertEqual(self.ready(), ((1,),))
        with self.assertRaises(pymysql.IntegrityError):
            self.restore()
        self.assertEqual(self.ready(), ((1,),))
        with self.source.connect() as source:
            self.assertEqual(copy.query(source, "SELECT name,password FROM users"), (("Private name", "private-hash"),))
            self.assertEqual(copy.query(source, "SELECT COUNT(*) FROM links"), ((2,),))

    def test_cloud_source_to_rust_migration_uses_one_spool_and_revokes_after_completion(self):
        active, peaks = set(), []
        temporary_file = copy.tempfile.TemporaryFile

        @contextlib.contextmanager
        def tracked(*args, **kwargs):
            with temporary_file(*args, **kwargs) as spool:
                descriptor = spool.fileno()
                active.add(descriptor)
                peaks.append(len(active))
                self.assertTrue(os.readlink(f"/proc/self/fd/{descriptor}").endswith(" (deleted)"))
                self.assertEqual(os.fstat(descriptor).st_mode & 0o777, 0o600)
                try:
                    yield spool
                finally:
                    active.remove(descriptor)

        environment = {"APP_ENV": "testing", "APP_DEBUG": "false", "APP_URL": "http://localhost",
                       "APP_KEY": "base64:" + "eHh4" * 10 + "eHg=", "BLOG_READONLY_COPY": "1",
                       "DATABASE_URL": f"mariadb://{self.target.user}:{self.target.password}@127.0.0.1/{self.target.database}",
                       "DB_CONNECTION": "mysql", "MAIL_MAILER": "log",
                       "PATH": str(ROOT / "target/debug") + os.pathsep + os.environ["PATH"]}
        with self.accounts.reader() as reader:
            def verify(connection):
                cloud.verify_runtime(connection)
                self.assertTrue(self.accounts.exists(reader.user))
                self.assertEqual(self.ready(), ((0,),))
                self.assertEqual(copy.query(connection, "SELECT id,title,submitted_by_user_id FROM posts WHERE published=TRUE"),
                                 ((81, "Public title", 71),))
                self.assertEqual(copy.query(connection, "SELECT id FROM links"), ((91,),))
                self.assertEqual(copy.query(connection, "SELECT id FROM newsletter_testimonials"), ((101,),))
            with patch.dict(os.environ, environment), patch.object(copy.tempfile, "TemporaryFile", tracked):
                result = cloud.copy_source(reader, self.target, SPOOL, cloud.migrate_runtime, verify)
            self.assertGreater(result["ciphertext_bytes"], 32)
            self.assertEqual(self.ready(), ((1,),))
        self.assertFalse(self.accounts.exists(reader.user))
        self.assertEqual(max(peaks), 1)
        self.assertEqual(active, set())
        with self.source.connect() as connection:
            self.assertEqual(copy.query(connection, "SELECT name,password FROM users"), (("Private name", "private-hash"),))

    def test_auth_digest_size_expiry_identity_caps_and_truncation_precede_writes(self):
        cases = [
            {"tag": b"0" * 32},
            {"ciphertext": bytes([self.ciphertext[0] ^ 1]) + self.ciphertext[1:]},
            {"ciphertext": self.ciphertext[:-1]},
            {"ciphertext": self.ciphertext + b"extra"},
            {"cap": len(self.ciphertext) - 1},
            {"sql_cap": 100},
        ]
        for updates in ({"expires": int(time.time()) - 1}, {"target": self.source.identity()}, {"id": "invalid"}):
            manifest = {**self.manifest, **updates}
            cases.append({"manifest": manifest, "tag": copy.authenticate(manifest, self.master)})
        for case in cases:
            with self.subTest(case=list(case)):
                with self.assertRaises(copy.CopyError):
                    self.restore(**case)
                self.unchanged()

    def test_complete_authenticated_decrypt_and_gzip_precede_target_writes(self):
        for compressed in (b"not gzip", gzip.compress(b"SELECT 1;")[:-4],
                           gzip.compress(b"SELECT 1;") + gzip.compress(b"SELECT 2;")):
            cipher, manifest, tag = self.envelope(compressed)
            with self.assertRaises((copy.CopyError, copy.zlib.error)):
                self.restore(cipher, manifest, tag)
            self.unchanged()
        # Even authenticated truncated CBC with matching digest must not reach MySQL.
        cipher = self.ciphertext[:-1]
        manifest = {**self.manifest, "size": len(cipher), "sha256": hashlib.sha256(cipher).hexdigest()}
        with self.assertRaises(copy.CopyError):
            self.restore(cipher, manifest, copy.authenticate(manifest, self.master))
        self.unchanged()

    def test_import_migration_verification_and_expiry_fail_closed(self):
        def fail(*_):
            raise copy.CopyError("Synthetic failure")

        for stage in ("migrate", "verify", "expiry"):
            def expired(_):
                self.manifest["expires"] = 0
            original_expiry = self.manifest["expires"]
            try:
                with self.subTest(stage=stage), self.assertRaises(copy.CopyError):
                    self.restore(**({stage: fail} if stage != "expiry" else {"verify": expired}))
                self.assertEqual(self.ready(), ((0,),))
            finally:
                self.manifest["expires"] = original_expiry
            with self.target.connect() as connection:
                copy.query(connection, "DELETE FROM rust_copy_transfers")
        cipher, manifest, tag = self.envelope(gzip.compress(b"THIS IS NOT SQL;"))
        with self.assertRaises(copy.CopyError):
            self.restore(cipher, manifest, tag)
        self.assertEqual(self.ready(), ((0,),))

    def test_reader_drain_and_single_owner_lock(self):
        reader = self.target.connect()
        reader.begin()
        copy.query(reader, "SELECT ready FROM rust_copy_preview_state WHERE id=1 LOCK IN SHARE MODE")
        errors, completed = [], threading.Event()
        def run():
            try:
                self.restore()
            except Exception as error:
                errors.append(error)
            finally:
                completed.set()
        thread = threading.Thread(target=run)
        # SIGALRM is main-thread only; run the exact undecorated body under this test's deadline.
        original = copy.restore
        with patch.object(copy, "restore", original.__wrapped__):
            thread.start()
            try:
                self.assertFalse(completed.wait(0.5))
                self.unchanged()
                lock = "freek-copy:" + hashlib.sha256(self.target.identity().encode()).hexdigest()[:40]
                with self.target.connect() as connection:
                    self.assertEqual(copy.query(connection, "SELECT GET_LOCK(%s,0)", (lock,)), ((0,),))
                reader.rollback()
                self.assertTrue(completed.wait(30))
            finally:
                reader.close()
                thread.join(35)
        if errors:
            raise errors[0]
        self.assertEqual(self.ready(), ((1,),))

    def test_temporary_select_only_account_deleted_on_export_success_and_failure(self):
        for failing in (False, True):
            user = None
            try:
                with self.accounts.reader() as reader:
                    user = reader.user
                    with reader.connect() as connection:
                        with self.assertRaises(pymysql.MySQLError):
                            copy.query(connection, "UPDATE users SET admin=FALSE")
                    if failing:
                        raise copy.CopyError("Synthetic export failure")
            except copy.CopyError:
                self.assertTrue(failing)
            self.assertIsNotNone(user)
            self.assertFalse(self.accounts.exists(user))
        with self.accounts.reader() as reader:
            user = reader.user
            with self.assertRaises(copy.CopyError):
                copy.export(reader, self.target, self.master, io.BytesIO(), cap=64)
        self.assertFalse(self.accounts.exists(user))

    def test_collision_never_deletes_unrelated_exact_user(self):
        suffix = secrets.token_hex(12)
        user = "copy_ro_" + suffix
        copy.query(self.admin, "CREATE USER %s@%s IDENTIFIED BY 'fixture-only'", (user, self.account_host))
        try:
            with patch.object(copy.secrets, "token_hex", return_value=suffix), self.assertRaises(copy.CopyError):
                with self.accounts.reader():
                    self.fail("Existing account accepted")
            self.assertTrue(self.accounts.exists(user))
        finally:
            copy.query(self.admin, "DROP USER %s@%s", (user, self.account_host))

    def test_orchestration_revokes_reader_before_restore_and_cleans_ciphertext(self):
        before = copy.query(self.admin, "SELECT User,Host FROM mysql.user WHERE LEFT(User,8)='copy_ro_' ORDER BY User,Host")
        files = set(SPOOL.iterdir())
        def verify(_):
            self.assertEqual(copy.query(self.admin, "SELECT User,Host FROM mysql.user WHERE LEFT(User,8)='copy_ro_' ORDER BY User,Host"), before)
            self.assertEqual(self.ready(), ((0,),))
        transfer = copy.copy(self.accounts, self.target, SPOOL, self.migrate, verify)
        with self.target.connect() as connection:
            self.assertEqual(copy.query(connection, "SELECT id FROM rust_copy_transfers"), ((transfer,),))
        self.assertEqual(self.ready(), ((1,),))
        def fail():
            raise copy.CopyError("Synthetic migration failure")
        with self.assertRaises(copy.CopyError):
            copy.copy(self.accounts, self.target, SPOOL, fail, verify)
        self.assertEqual(self.ready(), ((0,),))
        self.assertEqual(copy.query(self.admin, "SELECT User,Host FROM mysql.user WHERE LEFT(User,8)='copy_ro_' ORDER BY User,Host"), before)
        self.assertEqual(set(SPOOL.iterdir()), files)

    def test_deadline_and_termination_cleanup_accounts_and_children(self):
        for terminate in (False, True):
            user, child = None, None
            with self.subTest(terminate=terminate), self.assertRaises(copy.CopyError):
                with copy.time_limit(0.1), self.accounts.reader() as reader, copy.processes() as children:
                    user = reader.user
                    child = subprocess.Popen(["cat"], stdin=subprocess.PIPE, stdout=subprocess.DEVNULL)
                    children.append(child)
                    if terminate:
                        os.kill(os.getpid(), copy.signal.SIGTERM)
                    else:
                        with copy.time_limit(30):
                            time.sleep(2)
            self.assertIsNotNone(user)
            self.assertFalse(self.accounts.exists(user))
            self.assertIsNotNone(child.poll())
        self.unchanged()

    def test_disk_reserve_and_non_disposable_identity_are_mandatory(self):
        with patch.object(copy.shutil, "disk_usage", return_value=copy.shutil._ntuple_diskusage(100, 100, 0)):
            with self.assertRaises(copy.CopyError):
                self.restore()
            with self.assertRaises(copy.CopyError):
                copy.copy(self.accounts, self.target, SPOOL, self.migrate, lambda _: None)
        for target in (dataclasses.replace(self.target, host="remote.invalid"),
                       dataclasses.replace(self.target, database="freek_dev")):
            with self.assertRaises(copy.CopyError):
                copy.restore(io.BytesIO(), self.manifest, self.tag, self.master, target, SPOOL,
                             self.migrate, lambda _: None)
        self.unchanged()

    def test_missing_guard_and_foreign_grants_or_schema_fail_before_writes(self):
        with self.target.connect() as connection:
            copy.query(connection, "DELETE FROM rust_copy_preview_state")
        with self.assertRaises(copy.CopyError):
            self.restore()
        self.assertEqual(self.ready(), ())
        with self.target.connect() as connection:
            self.assertEqual(copy.query(connection, "SELECT name FROM users"), (("Target sentinel",),))
        with self.accounts.reader() as reader:
            copy.query(self.admin, "GRANT SELECT ON mysql.* TO %s@%s", (reader.user, self.account_host))
            with self.assertRaises(copy.CopyError):
                copy.export(reader, self.target, self.master, io.BytesIO())
        self.assertFalse(self.accounts.exists(reader.user))
        with self.source.connect() as connection:
            copy.query(connection, "CREATE TABLE unknown_secret (id INT PRIMARY KEY) ENGINE=InnoDB")
        try:
            with self.assertRaises(copy.CopyError):
                with self.accounts.reader():
                    self.fail("Unreviewed table accepted")
        finally:
            with self.source.connect() as connection:
                copy.query(connection, "DROP TABLE unknown_secret")


if __name__ == "__main__":
    unittest.main(verbosity=2)
