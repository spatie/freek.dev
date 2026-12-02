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
import tempfile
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
import dump_file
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
                             (("Private name", "copy-user-71@example.invalid", 0, None, None),))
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
                with self.accounts.reader() as reader, copy.processes() as children:
                    user = reader.user
                    child = subprocess.Popen(["cat"], stdin=subprocess.PIPE, stdout=subprocess.DEVNULL)
                    children.append(child)
                    with copy.time_limit(0.1):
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

    def supplied_dump(self):
        executable = copy.shutil.which("mariadb-dump") or copy.shutil.which("mysqldump")
        arguments = [executable, "--single-transaction", "--quick", "--skip-lock-tables",
                     "--no-create-info", "--complete-insert", "--skip-triggers", "--compact",
                     "--skip-add-locks", "--skip-disable-keys", "--skip-no-autocommit", "--hex-blob", "--no-tablespaces",
                     "--default-character-set=utf8mb4", "--tz-utc", "--protocol=TCP",
                     "--host=127.0.0.1", "--user=" + self.source.user, self.source.database]
        if "MariaDB" not in subprocess.check_output([executable, "--version"], text=True):
            arguments.insert(1, "--set-gtid-purged=OFF")
        return subprocess.check_output(arguments, env={**os.environ, "MYSQL_PWD": self.source.password}, stderr=subprocess.PIPE)

    def test_supplied_plain_and_gzip_files_roundtrip_real_dump_literals_and_native_migrations(self):
        control = "Freek's \\ path;\nUSE mysql; /*!50000 evil */ 🐘"
        with self.source.connect() as connection:
            copy.query(connection, "UPDATE posts SET text=%s WHERE id=81", (control,))
        sql = self.supplied_dump()
        for compressed in (False, True):
            if compressed:
                self.setUp()
            with self.subTest(gzip=compressed), tempfile.TemporaryDirectory(dir="/dev/shm", prefix="freek-fixture-") as directory:
                path = Path(directory) / "fixture.input"
                path.write_bytes(gzip.compress(sql) if compressed else sql)
                path.chmod(0o600)
                transfer = dump_file.import_file(path, self.target, SPOOL, self.migrate, copy.verify_sanitized)
                with self.target.connect() as connection:
                    self.assertEqual(copy.query(connection, "SELECT text FROM posts WHERE id=81"), ((control,),))
                    self.assertEqual(copy.query(connection, "SELECT id FROM rust_copy_transfers"), ((transfer,),))
                    self.assertEqual(copy.query(connection, "SELECT COUNT(*) FROM users WHERE admin=TRUE"), ((0,),))
                    self.assertEqual(copy.query(connection, "SELECT COUNT(*) FROM links WHERE status<>'approved'"), ((0,),))
                self.assertEqual(self.ready(), ((1,),))

    def test_supplied_dump_executable_sql_and_unknown_columns_rejected_before_readiness_or_data_writes(self):
        sql = self.supplied_dump()
        for attack in [b"USE mysql;", b"CREATE DATABASE escaped;", b"DROP TABLE `posts`;",
                       b"INSERT INTO mysql.user (`user`) VALUES ('escaped');", b"\\! touch forbidden\n",
                       b"source /etc/passwd;", b"LOAD DATA LOCAL INFILE '/etc/passwd' INTO TABLE `posts`;",
                       b"CREATE TRIGGER escaped BEFORE INSERT ON posts FOR EACH ROW SET @a=1;",
                       b"CREATE EVENT escaped ON SCHEDULE EVERY 1 SECOND DO DELETE FROM posts;",
                       b"CREATE DEFINER=CURRENT_USER PROCEDURE escaped() SELECT 1;",
                       b"/*!50000 CREATE TABLE escaped (id int) */;",
                       b"INSERT INTO `posts` (`id`) VALUES (SLEEP(1));",
                       b"INSERT INTO `rust_copy_preview_state` (`id`,`ready`) VALUES (1,1);",
                       b"INSERT INTO `posts` (`not_a_column`) VALUES (1);",
                       b"INSERT INTO `posts` (`id`) VALUES (83) ON DUPLICATE KEY UPDATE id=84;"]:
            with self.subTest(attack_class=attack.split(b" ")[0]), tempfile.TemporaryFile(dir=SPOOL) as encrypted:
                manifest, tag = dump_file.seal(io.BytesIO(sql + b"\n" + attack), self.target, self.master, encrypted)
                with self.assertRaises(copy.CopyError):
                    copy.restore_spooled(encrypted, manifest, tag, self.master, self.target,
                                         self.migrate, copy.verify_sanitized, supplied_dump=True)
                self.unchanged()

    def test_supplied_dump_private_file_policy_and_failed_verification_keep_closed(self):
        with self.assertRaises(copy.CopyError):
            dump_file.open_private(ROOT / "database/source/mysql-schema.sql")
        with tempfile.TemporaryDirectory(dir="/dev/shm", prefix="freek-fixture-") as directory:
            path = Path(directory) / "fixture.sql.gz"
            path.write_bytes(self.supplied_dump())  # Format detection uses bytes, not the extension.
            path.chmod(0o644)
            with self.assertRaises(copy.CopyError):
                dump_file.import_file(path, self.target, SPOOL, self.migrate, copy.verify_sanitized)
            self.unchanged()
            path.chmod(0o600)
            def reject(_):
                raise copy.CopyError("Synthetic verification failure")
            with self.assertRaisesRegex(copy.CopyError, "Synthetic verification failure"):
                dump_file.import_file(path, self.target, SPOOL, self.migrate, reject)
            self.assertEqual(self.ready(), ((0,),))

@unittest.skipUnless(os.environ.get("BLOG_LOCAL_COPY_TESTS") == "1", "explicit disposable test opt-in required")
class NativeFixtureReopenTests(unittest.TestCase):
    def test_native_fixture_reopen_requires_exact_existing_fixtures_idle_copy_and_target(self):
        port = int(os.environ.get("BLOG_NATIVE_FIXTURE_PORT", "3306"))
        self.admin = pymysql.connect(host="127.0.0.1", port=port, user="root", autocommit=True)
        self.addCleanup(self.admin.close)
        name = "freek_migration_test_cloud"
        self.assertFalse(copy.query(self.admin, "SELECT SCHEMA_NAME FROM information_schema.schemata WHERE SCHEMA_NAME=%s", (name,)),
                         "Native fixture check requires an absent, disposable exact-name database")
        copy.query(self.admin, "CREATE DATABASE " + copy.identifier(name))
        self.addCleanup(lambda: copy.query(self.admin, "DROP DATABASE " + copy.identifier(name)))
        self.admin.select_db(name)
        user, password = "reopen_" + secrets.token_hex(8), secrets.token_urlsafe(32)
        account_host = copy.query(self.admin, "SELECT SUBSTRING_INDEX(USER(),'@',-1)")[0][0]
        copy.query(self.admin, "CREATE USER %s@%s IDENTIFIED BY %s", (user, account_host, password))
        self.addCleanup(lambda: copy.query(self.admin, "DROP USER %s@%s", (user, account_host)))
        schema = "`" + name.replace("_", "\\_") + "`"
        copy.query(self.admin, f"GRANT ALL ON {schema}.* TO %s@%s", (user, account_host))
        fixture = copy.Database(name, user, password, port=port)
        environment = {**os.environ, "APP_ENV": "production", "APP_DEBUG": "false",
                       "APP_KEY": "base64:" + "eHh4" * 10 + "eHg=", "APP_URL": cloud.APP_URL,
                       "DATABASE_URL": f"mysql://{fixture.user}:{fixture.password}@127.0.0.1:{port}/{name}",
                       "DB_CONNECTION": "mysql", "BLOG_READONLY_COPY": "false", "MAIL_MAILER": "log",
                       "BLOG_CLOUD_FIXTURES": "1", "LARAVEL_CLOUD": "1"}

        def command(*arguments, overrides=None):
            return subprocess.run([str(ROOT / "target/debug/freek-dev"), *arguments],
                                  env={**environment, **(overrides or {})}, cwd=ROOT,
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=60)

        for arguments in [("fixtures:cloud",), ("migrate", "--force")]:
            result = command(*arguments)
            self.assertEqual(result.returncode, 0, result.stderr.decode())
        environment["BLOG_READONLY_COPY"] = "true"
        with fixture.connect() as connection:
            copy.query(connection, "UPDATE rust_copy_preview_state SET ready=FALSE")
            copy.query(connection, "INSERT INTO password_reset_tokens (email,token,created_at) VALUES ('synthetic-reset-one','not-a-token-one',NOW()),('unclassified-reset-two','not-a-token-two','2000-01-01')")
            runtime = {
                "password_reset_tokens": None,
                "password_resets": "INSERT INTO password_resets (email,token) VALUES ('legacy-reset','not-a-token')",
                "cache": "INSERT INTO cache VALUES ('php-rate-limit-counter','3',9999999999)",
                "cache_locks": "INSERT INTO cache_locks VALUES ('php-lock','unknown-owner',9999999999)",
                "response_cache": "INSERT INTO response_cache VALUES ('php-response','stale',1)",
                "rust_cache": "INSERT INTO rust_cache VALUES ('native-rate-limit-counter','7',NOW()+INTERVAL 1 DAY)",
                "rust_cache_locks": "INSERT INTO rust_cache_locks VALUES ('native-lock','unknown-owner',NOW()+INTERVAL 1 DAY)",
                "rust_edge_invalidations": "INSERT INTO rust_edge_invalidations VALUES ('https://example.invalid/purge',2,1,9999999999,'unknown-owner')",
                "rust_post_image_requests": "INSERT INTO rust_post_image_requests VALUES (123,2,1,9999999999,NULL)",
                "sessions": "INSERT INTO sessions (id,payload,last_activity) VALUES ('php-session','opaque',1)",
                "rust_sessions": "INSERT INTO rust_sessions (id,payload,last_activity) VALUES ('native-session','opaque',NOW())",
                "failed_jobs": "INSERT INTO failed_jobs (uuid,connection,queue,payload,exception) VALUES ('php-failed','database','default','opaque','failed')",
                "job_batches": "INSERT INTO job_batches (id,name,total_jobs,pending_jobs,failed_jobs,failed_job_ids,created_at) VALUES ('php-batch','pending',3,2,1,'[]',1)",
                "rust_jobs": "INSERT INTO rust_jobs (queue,payload,available_at,created_at) VALUES ('default','opaque',NOW(),NOW())",
                "rust_failed_jobs": "INSERT INTO rust_failed_jobs (job_id,connection,queue,payload,error,failed_at) VALUES ('native-failed','database','default','opaque','failed',NOW())",
                "rust_job_batches": "INSERT INTO rust_job_batches (id,total_jobs,pending_jobs,failed_jobs,options,created_at) VALUES ('native-batch',5,4,1,'{}',NOW())",
                "rust_job_batch_jobs": "INSERT INTO rust_job_batch_jobs VALUES ('native-batch','native-job','pending')",
            }
            for sql in runtime.values():
                if sql:
                    copy.query(connection, sql)
            runtime_counts = {table: copy.query(connection, f"SELECT COUNT(*) FROM `{table}`") for table in runtime}
            baseline = copy.query(connection, "SELECT id,title,slug,text,html,published,original_content FROM posts ORDER BY id")

            def rejected(overrides=None, reason=None, operation="fixtures:reopen-preview"):
                result = command(operation, overrides=overrides)
                self.assertNotEqual(result.returncode, 0)
                output = result.stdout.decode() + result.stderr.decode()
                if reason:
                    self.assertIn(reason, output)
                for private_value in ("real@example.invalid", "unknown_private_state", "sensitive_provenance", "unclassified-reset-two", "not-a-token-one", "unknown-owner", "opaque"):
                    self.assertNotIn(private_value, output)
                self.assertEqual(copy.query(connection, "SELECT ready FROM rust_copy_preview_state"), ((0,),))
                for table, count in runtime_counts.items():
                    self.assertEqual(copy.query(connection, f"SELECT COUNT(*) FROM `{table}`"), count, table)
                self.assertEqual(copy.query(connection, "SELECT id,title,slug,text,html,published,original_content FROM posts ORDER BY id"), baseline)

            rejected({"APP_URL": "https://freek.dev"})
            rejected({"BLOG_READONLY_COPY": "false"})
            rejected({"DATABASE_URL": environment["DATABASE_URL"].replace(name, "freek_migration_test_wrong_target")})
            for change, undo, reason in [
                ("INSERT INTO rust_copy_transfers VALUES ('partial-fixture-transfer')", "DELETE FROM rust_copy_transfers", "Copy ledger is not empty"),
                ("INSERT INTO users (id,name,email,password) VALUES (1,'Not a fixture','real@example.invalid','private')", "DELETE FROM users", "Required-empty fixture table rejected: users"),
                ("UPDATE posts SET html='<p>Real or ambiguous content</p>' WHERE id=1", None, "Synthetic post provenance differs"),
                ("DELETE FROM migrations WHERE migration='2026_12_01_000008_upgrade_native_search'", None, "Migration inventory differs"),
                ("CREATE TABLE unknown_private_state (id INT PRIMARY KEY)", "DROP TABLE unknown_private_state", "unrecognized table count 1"),
                ("CREATE TRIGGER fixture_probe BEFORE UPDATE ON posts FOR EACH ROW SET @fixture_probe=1", "DROP TRIGGER fixture_probe", "Unexpected executable or nontransactional schema state"),
            ]:
                with self.subTest(rejected_change=change.split()[0]):
                    saved = copy.query(connection, "SELECT migration,batch FROM migrations WHERE migration='2026_12_01_000008_upgrade_native_search'")
                    # MySQL's binary-log policy requires the disposable operator for trigger DDL.
                    actor = self.admin if "TRIGGER" in change else connection
                    copy.query(actor, change)
                    current = baseline
                    if change.startswith("UPDATE posts"):
                        baseline = copy.query(connection, "SELECT id,title,slug,text,html,published,original_content FROM posts ORDER BY id")
                    rejected(reason=reason)
                    if change.startswith("INSERT INTO users "):
                        self.assertEqual(copy.query(connection, "SELECT COUNT(*) FROM users"), ((1,),))
                    baseline = current
                    if undo:
                        copy.query(actor, undo)
                    elif change.startswith("UPDATE posts"):
                        copy.query(connection, "UPDATE posts SET html=%s WHERE id=1", (baseline[0][4],))
                    else:
                        copy.query(connection, "INSERT INTO migrations (migration,batch) VALUES (%s,%s)", saved[0])
            copy.query(connection, "ALTER TABLE migrations CHANGE migration sensitive_provenance VARCHAR(255) NOT NULL")
            try:
                rejected(reason="Database/configuration operation failed at the last reported check")
            finally:
                copy.query(connection, "ALTER TABLE migrations CHANGE sensitive_provenance migration VARCHAR(255) NOT NULL")
            # Fail after runtime deletion, proving every runtime category is rolled back.
            copy.query(connection, "ALTER TABLE posts ADD CONSTRAINT fixture_secret_length CHECK (CHAR_LENGTH(preview_secret)<64)")
            try:
                rejected(reason="Database/configuration operation failed at the last reported check")
            finally:
                copy.query(connection, "ALTER TABLE posts DROP CONSTRAINT fixture_secret_length")
            for host in [cloud.TARGET_HOST, cloud.TARGET_CLUSTER + ".eu-central-1.db.laravel.cloud"]:
                lock = "freek-copy:" + hashlib.sha256(f"{host}:3306/{name}".encode()).hexdigest()[:40]
                self.assertEqual(copy.query(connection, "SELECT GET_LOCK(%s,0)", (lock,)), ((1,),))
                try:
                    rejected()
                finally:
                    copy.query(connection, "SELECT RELEASE_LOCK(%s)", (lock,))
            copy.query(connection, "CREATE TABLE suspicious_login_attempts_v1 (id INT PRIMARY KEY)")
            copy.query(connection, "INSERT INTO suspicious_login_attempts_v1 VALUES (1)")
            rejected()
            copy.query(connection, "DELETE FROM suspicious_login_attempts_v1")
            result = command("fixtures:reopen-preview")
            self.assertEqual(result.returncode, 0, result.stdout.decode() + result.stderr.decode())
            self.assertEqual(copy.query(connection, "SELECT ready FROM rust_copy_preview_state"), ((1,),))
            self.assertEqual(copy.query(connection, "SELECT id,title,slug,text,html,published,original_content FROM posts ORDER BY id"), baseline)
            self.assertEqual(copy.query(connection, "SELECT COUNT(*) FROM posts WHERE preview_secret REGEXP '^[A-F0-9]{64}$'"), ((3,),))
            for table in runtime:
                self.assertEqual(copy.query(connection, f"SELECT COUNT(*) FROM `{table}`"), ((0,),), table)
            self.assertIn("reset-token rows awaiting approved sanitation=2; readiness=false", result.stdout.decode() + result.stderr.decode())
            self.assertIn("reset tokens removed=2; reset tokens remaining=0; readiness=true", result.stdout.decode() + result.stderr.decode())
            self.assertNotEqual(command("fixtures:reopen-preview").returncode, 0, "Already-open state is not a force-reopen path")
            original = baseline
            copy.query(connection, "UPDATE rust_copy_preview_state SET ready=FALSE")
            copy.query(connection, "UPDATE posts SET html='ambiguous old fixture',preview_secret='short'")
            copy.query(connection, "INSERT INTO users (id,name,email,password) VALUES (1,'Not a fixture','real@example.invalid','private')")
            copy.query(connection, "INSERT INTO links (user_id,title,slug,url,status) VALUES (1,'Old link','old','https://example.invalid','pending')")
            copy.query(connection, "INSERT INTO suspicious_login_attempts_v1 VALUES (9)")
            copy.query(connection, "INSERT INTO password_reset_tokens (email,token) VALUES ('unclassified-reset-two','not-a-token-one')")
            for sql in runtime.values():
                if sql:
                    copy.query(connection, sql)
            runtime_counts = {table: copy.query(connection, f"SELECT COUNT(*) FROM `{table}`") for table in runtime}
            baseline = copy.query(connection, "SELECT id,title,slug,text,html,published,original_content FROM posts ORDER BY id")
            rejected({"APP_URL": "https://freek.dev"}, operation="fixtures:reset-preview")
            for change, undo, reason in [
                ("INSERT INTO rust_copy_transfers VALUES ('pending-reset-copy')", "DELETE FROM rust_copy_transfers", "Copy ledger is not empty"),
                ("CREATE TABLE unknown_private_state (id INT PRIMARY KEY)", "DROP TABLE unknown_private_state", "unrecognized table count 1"),
                ("ALTER TABLE rust_copy_preview_state ADD CONSTRAINT fixture_stay_closed CHECK (ready=0)", "ALTER TABLE rust_copy_preview_state DROP CONSTRAINT fixture_stay_closed", "Database/configuration operation failed at the last reported check"),
            ]:
                copy.query(connection, change)
                try:
                    rejected(reason=reason, operation="fixtures:reset-preview")
                    for table in ("users", "links", "suspicious_login_attempts_v1"):
                        self.assertEqual(copy.query(connection, f"SELECT COUNT(*) FROM `{table}`"), ((1,),), table)
                finally:
                    copy.query(connection, undo)
            migration = copy.query(connection, "SELECT migration,batch FROM migrations WHERE migration='2026_12_01_000008_upgrade_native_search'")[0]
            copy.query(connection, "DELETE FROM migrations WHERE migration=%s", (migration[0],))
            try:
                rejected(reason="Migration inventory differs", operation="fixtures:reset-preview")
            finally:
                copy.query(connection, "INSERT INTO migrations (migration,batch) VALUES (%s,%s)", migration)
            lock = "freek-copy:" + hashlib.sha256(f"{cloud.TARGET_HOST}:3306/{name}".encode()).hexdigest()[:40]
            copy.query(connection, "SELECT GET_LOCK(%s,0)", (lock,))
            try:
                rejected(reason="Restore is active or pending", operation="fixtures:reset-preview")
            finally:
                copy.query(connection, "SELECT RELEASE_LOCK(%s)", (lock,))
            result = command("fixtures:reset-preview")
            self.assertEqual(result.returncode, 0, result.stdout.decode() + result.stderr.decode())
            self.assertIn("Committed isolated fixture reset rows removed:", result.stdout.decode() + result.stderr.decode())
            self.assertEqual(copy.query(connection, "SELECT ready FROM rust_copy_preview_state"), ((1,),))
            self.assertEqual(copy.query(connection, "SELECT id,title,slug,text,html,published,original_content FROM posts ORDER BY id"), original)
            for table in [*runtime, "users", "links", "suspicious_login_attempts_v1", "rust_copy_transfers"]:
                self.assertEqual(copy.query(connection, f"SELECT COUNT(*) FROM `{table}`"), ((0,),), table)
            self.assertEqual(copy.query(connection, "SELECT COUNT(*) FROM posts WHERE preview_secret REGEXP '^[A-F0-9]{64}$'"), ((3,),))
            self.assertNotEqual(command("fixtures:reset-preview").returncode, 0, "Reset also requires closed readiness")
            result = subprocess.run(
                ["cargo", "test", "--lib", "--all-features", "--locked", "--offline",
                 "fixture_index::tests::operator_refuses_drift_then_indexes_only_verified_fixture_pages",
                 "--", "--ignored"],
                env={**environment, "BLOG_FIXTURE_INDEX_TEST_MYSQL_URL": environment["DATABASE_URL"]},
                cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=180,
            )
            self.assertEqual(result.returncode, 0, result.stdout.decode() + result.stderr.decode())


@unittest.skipUnless(os.environ.get("BLOG_LOCAL_COPY_TESTS") == "1", "explicit disposable test opt-in required")
class NativeImportedIndexTests(unittest.TestCase):
    def test_imported_index_uses_native_public_pages_and_rolls_back_failed_replacement(self):
        port = int(os.environ.get("BLOG_NATIVE_FIXTURE_PORT", "3306"))
        admin = pymysql.connect(host="127.0.0.1", port=port, user="root", autocommit=True)
        self.addCleanup(admin.close)
        name = "freek_migration_test_rust"
        self.assertFalse(copy.query(admin, "SELECT SCHEMA_NAME FROM information_schema.schemata WHERE SCHEMA_NAME=%s", (name,)),
                         "Imported-index rehearsal requires an absent disposable loopback database")
        copy.query(admin, "CREATE DATABASE " + copy.identifier(name))
        self.addCleanup(lambda: copy.query(admin, "DROP DATABASE " + copy.identifier(name)))
        for path in (ROOT / "database/source/mysql-schema.sql", ROOT / "tests/fixtures/mysql-source-additions.sql"):
            with path.open("rb") as source:
                subprocess.run(["mysql", "--protocol=TCP", "--host=127.0.0.1", f"--port={port}", "--user=root", name],
                               stdin=source, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, check=True)
        environment = {**os.environ, "APP_ENV": "testing", "APP_DEBUG": "false",
                       "APP_KEY": "base64:" + "eHh4" * 10 + "eHg=", "APP_URL": cloud.APP_URL,
                       "DATABASE_URL": f"mysql://root@127.0.0.1:{port}/{name}",
                       "DB_CONNECTION": "mysql", "BLOG_READONLY_COPY": "true", "MAIL_MAILER": "log"}
        result = subprocess.run([str(ROOT / "target/debug/freek-dev"), "migrate", "--force"], env=environment,
                                cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=60)
        self.assertEqual(result.returncode, 0, result.stderr.decode())
        admin.select_db(name)
        for sql in [
            "UPDATE rust_copy_preview_state SET ready=TRUE",
            "INSERT INTO rust_copy_transfers VALUES ('9f3ea693-0e5a-3b85-1609-de27249ccfc4')",
            "INSERT INTO posts (id,title,slug,text,html,published,archived,original_content,preview_secret,publish_date) VALUES (81,'Public title','public-title','Public body','<p>Public body</p>',TRUE,FALSE,FALSE,'redacted',NOW()),(83,'Asymmetric title','asymmetric-title','Asymmetric original','<p>Asymmetric original</p>',TRUE,FALSE,TRUE,'redacted',NOW()),(84,'Archive','archive','archived-sentinel','<p>archived-sentinel</p>',TRUE,TRUE,FALSE,'redacted',NOW()),(85,'Private draft','private-draft','private-draft-word','<p>private-draft-word</p>',FALSE,FALSE,FALSE,'redacted',NULL)",
            "INSERT INTO rust_cache VALUES ('preservation-sentinel','unchanged','2099-01-01')",
        ]:
            copy.query(admin, sql)
        # Public attribution is the only copied account projection retained by sanitation.
        for identifier in range(71, 77):
            copy.query(admin, "INSERT INTO users (id,name,email,password,remember_token,twitter_handle,admin,email_verified_at) VALUES (%s,%s,%s,'private-hash','private-token','private-handle',TRUE,NOW())",
                       (identifier, f"Public display {identifier}", f"private-{identifier}@example.invalid"))
        for sql in [
            "UPDATE posts SET submitted_by_user_id=71 WHERE id=81",
            "UPDATE posts SET submitted_by_user_id=72 WHERE id=84",
            "UPDATE posts SET submitted_by_user_id=73 WHERE id=85",
            "INSERT INTO links (id,user_id,title,slug,url,status) VALUES (91,74,'Public link','public-link','https://example.invalid/public','approved'),(92,75,'Private link','private-link','https://example.invalid/private','pending')",
        ]:
            copy.query(admin, sql)
        copy.sanitized(admin)
        self.assertEqual(copy.query(admin, "SELECT id,name FROM users ORDER BY id"),
                         ((71,"Public display 71"),(72,"Preview reader 72"),(73,"Preview reader 73"),
                          (74,"Public display 74"),(75,"Preview reader 75"),(76,"Preview reader 76")))
        self.assertEqual(copy.query(admin, "SELECT COUNT(*) FROM users WHERE password LIKE 'copy-disabled:%' AND admin=FALSE AND remember_token IS NULL AND twitter_handle IS NULL AND email_verified_at IS NULL AND email=CONCAT('copy-user-',id,'@example.invalid')"), ((6,),))
        copy.query(admin, "INSERT INTO rust_cache VALUES ('preservation-sentinel','unchanged','2099-01-01')")
        result = subprocess.run(
            ["cargo", "test", "--lib", "--all-features", "--locked", "--offline", "copy_index::tests::indexes_public_imported_posts_and_preserves_existing_index_on_failure", "--", "--ignored", "--nocapture"],
            env={**environment, "BLOG_IMPORTED_INDEX_TEST_MYSQL_URL": environment["DATABASE_URL"]},
            cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=180)
        self.assertEqual(result.returncode, 0, result.stdout.decode() + result.stderr.decode())


if __name__ == "__main__":
    unittest.main(verbosity=2)
