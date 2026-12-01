"""Synthetic Cloud-adapter contracts with an API fake and loopback TLS-rejection peer."""

import base64
import contextlib
import copy
import dataclasses
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import secrets
import shlex
import signal
import socket
import ssl
import struct
import subprocess
import sys
import tempfile
import threading
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import cloud_copy
import cloud_copy_accounts as accounts
import cloud_copy_runtime as runtime
import copy_credentials as envelope
import copy_preview
import dump_file

SPOOL = ROOT / ".amp/in/orb-backup"


def setUpModule():
    SPOOL.mkdir(parents=True, exist_ok=True)


class SuppliedDumpTests(unittest.TestCase):
    def test_streamed_dump_literal_contract_preserves_values_and_rejects_executable_framing(self):
        sql = (b"/*!40101 SET @OLD_SQL_MODE=@@SQL_MODE, SQL_MODE='NO_AUTO_VALUE_ON_ZERO' */;\n"
               b"SET TIME_ZONE='+00:00'; SET NAMES utf8mb4;\n"
               b"INSERT INTO `posts` (`id`,`text`,`html`) VALUES (81,'quote\\' \\n \\0 ; \\\\ ''pair''',NULL),(82,'hex',0x00ff);\n")
        expected = [(81, "quote' \n \0 ; \\ 'pair'", None), (82, "hex", b"\0\xff")]
        for size in [1, 2, 7, 65536]:
            with self.subTest(chunk_size=size):
                parsed = [dump_file.parse(statement) for statement in dump_file.statements(
                    sql[index:index + size] for index in range(0, len(sql), size))]
                self.assertEqual([value[2] for value in parsed if value], [expected])
        for statement in [b"LOCK TABLES `posts` WRITE", b"UNLOCK TABLES", b"DELIMITER $$", b"SET GLOBAL SQL_MODE=''",
                          b"SET SQL_MODE='NO_BACKSLASH_ESCAPES'", b"SET TIME_ZONE='+02:00'",
                          b"SET CHARACTER_SET_CLIENT='latin1'", b"/*!50000 SELECT 1 */",
                          b"INSERT INTO `freek_dev`.`posts` (`id`) VALUES (81)",
                          b"INSERT INTO `posts` VALUES (81)", b"INSERT INTO `posts` (`id`) SELECT 81"]:
            with self.subTest(statement_kind=statement.split(b" ")[0]), self.assertRaises(copy_preview.CopyError):
                dump_file.parse(statement)
        with self.assertRaises(copy_preview.CopyError):
            list(dump_file.statements([b"INSERT INTO `posts` (`text`) VALUES ('unterminated);\n"]))
        with self.assertRaises(copy_preview.CopyError):
            list(dump_file.statements([b"x" * 65], cap=64))

    def test_plain_gzip_expansion_and_complete_file_boundaries_are_enforced(self):
        raw = b"asymmetric-control-5729" * 11
        for value in [raw, gzip.compress(raw)]:
            self.assertEqual(b"".join(dump_file.expanded(io.BytesIO(value), cap=len(raw))), raw)
            with self.assertRaises(copy_preview.CopyError):
                b"".join(dump_file.expanded(io.BytesIO(value), cap=len(raw) - 1))
        for value in [gzip.compress(raw)[:-1], gzip.compress(raw) + b"trailing", gzip.compress(raw) * 2]:
            with self.assertRaises(copy_preview.CopyError):
                b"".join(dump_file.expanded(io.BytesIO(value)))


class EnvelopeReceiverTests(unittest.TestCase):
    def setUp(self):
        self.key = "base64:" + base64.b64encode(secrets.token_bytes(32)).decode()
        self.environment = {**os.environ, "APP_KEY": self.key, "APP_URL": runtime.APP_URL,
                            "BLOG_READONLY_COPY": "1", "PYTHONDONTWRITEBYTECODE": "1",
                            "DATABASE_URL": "mysql://synthetic_user:synthetic_unique_password@"
                                            + runtime.TARGET_CLUSTER + ".eu-central-1.db.laravel.cloud/" + runtime.DATABASE}
        self.payload = {"environment": runtime.ENVIRONMENT, "app_url": runtime.APP_URL, "mode": "facts"}

    def test_target_uses_only_same_cluster_canonical_proxy_and_preserves_decoded_credentials(self):
        with patch.dict(os.environ, self.environment):
            for host in [runtime.TARGET_HOST, runtime.TARGET_CLUSTER + ".eu-central-1.db.laravel.cloud"]:
                with patch.dict(os.environ, {"DATABASE_URL": "mysql://reader%2Bname:p%40ss%252B@" + host + "/" + runtime.DATABASE}):
                    target = runtime.runtime_target()
                    self.assertEqual((target.host, target.port, target.database, target.user, target.password),
                                     (runtime.TARGET_HOST, 3306, runtime.DATABASE, "reader+name", "p@ss%2B"))
                    target.validate()
                    with self.assertRaises(copy_preview.CopyError):
                        dataclasses.replace(target, host=runtime.SOURCE_HOST).validate()
            for endpoint in [runtime.SOURCE_HOST, "other.invalid", runtime.TARGET_HOST + ".evil.invalid",
                             runtime.TARGET_HOST + ":3307"]:
                with patch.dict(os.environ, {"DATABASE_URL": "mysql://reader:password@" + endpoint + "/" + runtime.DATABASE}):
                    with self.assertRaises(copy_preview.CopyError):
                        runtime.runtime_target()

    def test_envelope_rejects_changed_ciphertext_wrong_key_expiry_future_and_size(self):
        sealed = envelope.seal({"asymmetric_control": 5729}, self.key)
        self.assertEqual(envelope.unseal(sealed, self.key), {"asymmetric_control": 5729})
        changed = bytearray(base64.b64decode(sealed))
        changed[-1] ^= 1
        for candidate, key in [(base64.b64encode(changed).decode(), self.key),
                               (sealed, "base64:" + base64.b64encode(b"z" * 32).decode()),
                               ("a" * (envelope.LIMIT + 1), self.key)]:
            with self.assertRaises(ValueError):
                envelope.unseal(candidate, key)
        for when in [1, 9999999999]:
            with patch.object(envelope.time, "time", return_value=when):
                candidate = envelope.seal(self.payload, self.key)
            with self.assertRaises(ValueError):
                envelope.unseal(candidate, self.key)

    def test_sealed_target_api_credentials_are_probe_only_and_never_logged(self):
        payload = {**self.payload, "mode": "probe", "target_credentials": {
            "user": "different-api-fixture-user", "password": "different-api-fixture-password"}}
        output = io.StringIO()
        with patch.dict(os.environ, self.environment), contextlib.redirect_stdout(output), patch.object(runtime, "probe_runtime") as probe:
            runtime.run(envelope.seal(payload, self.key))
            source, target = probe.call_args.args
            self.assertIsNone(source)
            self.assertEqual((target.host, target.user, target.password),
                             (runtime.TARGET_HOST, payload["target_credentials"]["user"], payload["target_credentials"]["password"]))
            self.assertEqual(json.loads(output.getvalue()), {"target_credential_comparison": {
                "username_matches_injected": False, "password_matches_injected": False}})
            for secret in payload["target_credentials"].values():
                self.assertNotIn(secret, output.getvalue())
            probe.reset_mock()
            with self.assertRaises(copy_preview.CopyError):
                runtime.run(envelope.seal({**payload, "mode": "copy"}, self.key))
            probe.assert_not_called()

    def synthetic(self):
        sql = b"SELECT 'synthetic-private-control-5729';\n" * 3127
        master = secrets.token_bytes(32)
        with patch.dict(os.environ, self.environment), copy_preview.processes() as children:
            target = runtime.runtime_target()
            with tempfile.TemporaryFile(dir=SPOOL) as compressed:
                compressed.write(gzip.compress(sql))
                compressed.seek(0)
                output = io.BytesIO()
                manifest = copy_preview.seal_stream(compressed, target, master, output, children)
            return {**self.payload, "mode": "synthetic", "target": target.identity(), "manifest": manifest,
                    "master": base64.b64encode(master).decode(), "ciphertext": base64.b64encode(output.getvalue()).decode(),
                    "tag": base64.b64encode(copy_preview.authenticate(manifest, master)).decode(),
                    "sql_sha256": hashlib.sha256(sql).hexdigest(), "sql_size": len(sql)}

    def test_single_command_bundles_real_receiver_and_never_logs_or_connects_credentials(self):
        payload = self.synthetic()
        command = cloud_copy.command(payload, self.key)
        self.assertLess(len(command), 150000)
        for secret in [self.key, "synthetic_unique_password", payload["master"], "synthetic-private-control-5729"]:
            self.assertNotIn(secret, command)
        result = subprocess.run(shlex.split(command), env=self.environment, capture_output=True, text=True, timeout=30)
        self.assertEqual(result.returncode, 0, result.stderr)
        data = json.loads(result.stdout)
        self.assertEqual(data["synthetic_receiver"], "passed")
        self.assertEqual(data["expanded_bytes"], payload["sql_size"])
        self.assertEqual(data["database_connections"], 0)
        self.assertEqual(data["database_writes"], 0)
        self.assertNotIn("synthetic_unique_password", result.stdout + result.stderr)

    def test_runtime_identity_and_inner_authentication_reject_before_database_use(self):
        payload = self.synthetic()
        with patch.dict(os.environ, self.environment):
            for changed in [{"target": "other.invalid:3306/freek_migration_test_cloud"},
                            {"tag": base64.b64encode(b"x" * 32).decode()},
                            {"sql_sha256": "0" * 64}, {"mode": "restore"}]:
                with self.subTest(changed=list(changed)), self.assertRaises(copy_preview.CopyError):
                    runtime.run(envelope.seal({**payload, **changed}, self.key))
            for variables in [{"APP_URL": "https://freek.dev"}, {"BLOG_READONLY_COPY": "0"},
                              {"DATABASE_URL": "mysql://synthetic:synthetic@db.example.invalid/freek_dev"}]:
                with patch.dict(os.environ, variables), self.assertRaises(copy_preview.CopyError):
                    runtime.run(envelope.seal(payload, self.key))

    def test_budget_cases_are_bounded_and_reject_overflow_and_expansion(self):
        cap, sql_cap = 2 * 1024 * 1024, 4 * 1024 * 1024
        with patch.dict(os.environ, self.environment), patch.object(tempfile, "tempdir", str(SPOOL)):
            target = runtime.runtime_target()
            near = runtime.budget_case(target, "near_cap", cap - copy_preview.BLOCK, cap, sql_cap)
            over = runtime.budget_case(target, "over_cap", cap + copy_preview.BLOCK, cap, sql_cap)
            expanded = runtime.budget_case(target, "high_expansion", sql_cap + copy_preview.BLOCK, cap, sql_cap)
        self.assertEqual(near["result"], "passed")
        self.assertGreater(near["ciphertext_spool_bytes"], cap - copy_preview.BLOCK)
        self.assertLessEqual(near["ciphertext_spool_bytes"], cap)
        self.assertEqual(near["cap_plus_one"], "rejected")
        self.assertEqual(over["result"], "rejected")
        self.assertLessEqual(over["ciphertext_spool_bytes"], cap)
        self.assertEqual(expanded["result"], "rejected")
        self.assertEqual(expanded["reason"], "expanded cap")

    def test_source_guard_and_bundled_production_mode_remain_disabled(self):
        source = runtime.CloudSource("freek_dev", "copy_ro_" + "a" * 24, "synthetic-private-readonly-password",
                                     runtime.SOURCE_HOST, 3306)
        source.validate()
        for changes in [{"database": runtime.DATABASE}, {"user": "root"}, {"host": "other.invalid"}, {"port": 3307}]:
            with self.assertRaises(copy_preview.CopyError):
                dataclasses.replace(source, **changes).validate()
        command = cloud_copy.copy_command({"user": source.user, "password": source.password,
                                           "LARAVEL_CLOUD_TOKEN": "synthetic-never-forward-cloud-token"}, self.key)
        for secret in [source.password, self.key, "synthetic-never-forward-cloud-token"]:
            self.assertNotIn(secret, command)
        result = subprocess.run(shlex.split(command), env=self.environment, capture_output=True, text=True, timeout=30)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Production copy execution is disabled", result.stderr)

    def test_remote_tls_cannot_downgrade_and_send_authentication_to_plain_peer(self):
        capabilities = (copy_preview.pymysql.constants.CLIENT.PROTOCOL_41
                        | copy_preview.pymysql.constants.CLIENT.SECURE_CONNECTION
                        | copy_preview.pymysql.constants.CLIENT.PLUGIN_AUTH)
        greeting = (b"\x0a8.0.46\0" + struct.pack("<I", 5729) + b"12345678\0"
                    + struct.pack("<H", capabilities & 65535) + b"\x2d" + struct.pack("<H", 2)
                    + struct.pack("<H", capabilities >> 16) + b"\x15" + b"\0" * 10
                    + b"abcdefghijkl\0mysql_native_password\0")
        received, errors = [], []
        with socket.socket() as server:
            server.bind(("127.0.0.1", 0))
            server.listen(1)
            server.settimeout(5)
            def peer():
                try:
                    connection, _ = server.accept()
                    with connection:
                        connection.settimeout(5)
                        connection.sendall(len(greeting).to_bytes(3, "little") + b"\0" + greeting)
                        received.append(connection.recv(4096))
                except OSError as error:
                    errors.append(type(error).__name__)
            thread = threading.Thread(target=peer)
            thread.start()
            try:
                with self.assertRaisesRegex(copy_preview.CopyError, "refused TLS"):
                    copy_preview.TLSConnection(host="127.0.0.1", port=server.getsockname()[1],
                                               user="synthetic-only-user", password="synthetic-only-password",
                                               ssl=ssl.create_default_context(), connect_timeout=5, read_timeout=5)
            finally:
                thread.join(7)
        self.assertFalse(thread.is_alive())
        self.assertEqual(errors, [])
        self.assertEqual(received, [b""])

    def test_non_export_probe_reads_only_grants_and_metadata_without_opening_copy(self):
        source_connection, target_connection = object(), object()

        def readonly_query(connection, sql, parameters=None):
            source = connection is source_connection
            database = "freek_dev" if source else runtime.DATABASE
            if sql == "SHOW GRANTS FOR CURRENT_USER":
                privileges = "SELECT" if source else "ALL PRIVILEGES"
                escaped = database.replace("_", "\\_")
                return ((f"GRANT {privileges} ON `{escaped}`.* TO 'synthetic'@'%'",),)
            if sql == "SELECT DATABASE()":
                return ((database,),)
            if sql.startswith("SELECT TABLE_NAME,TABLE_TYPE,ENGINE FROM information_schema.TABLES"):
                return tuple((name, "BASE TABLE", "InnoDB") for name in ["posts", "users", "migrations"])
            if sql.startswith("SELECT COUNT(*) FROM information_schema."):
                return ((0,),)
            if sql == "SHOW SESSION STATUS LIKE 'Ssl_cipher'":
                return (("Ssl_cipher", "TLS_AES_256_GCM_SHA384"),)
            if sql.startswith("SELECT COALESCE(SUM(DATA_LENGTH+INDEX_LENGTH),0) FROM information_schema.TABLES"):
                return ((5729,),)
            raise AssertionError("Probe attempted an unapproved query")

        payload = {**self.payload, "mode": "probe", "source": dataclasses.asdict(runtime.CloudSource(
            "freek_dev", "copy_ro_" + "a" * 24, "synthetic-password", runtime.SOURCE_HOST, 3306))}
        with patch.dict(os.environ, self.environment), patch.object(
                runtime.CloudSource, "connect", return_value=contextlib.nullcontext(source_connection)), patch.object(
                runtime.CloudTarget, "connect", return_value=contextlib.nullcontext(target_connection)), patch.object(
                copy_preview, "query", side_effect=readonly_query):
            result = runtime.run(envelope.seal(payload, self.key))
            del payload["source"]
            target_only = runtime.run(envelope.seal(payload, self.key))
        self.assertEqual(result["database_writes"], 0)
        self.assertEqual(result["row_exports"], 0)
        self.assertEqual(result["non_export_probe"]["source"]["estimated_table_bytes"], 5729)
        self.assertFalse(result["non_export_probe"]["target"]["readiness_guard_present"])
        self.assertEqual(set(target_only["non_export_probe"]), {"target"})


class FakeCloud:
    def __init__(self, journal):
        self.journal = journal
        self.records = {}
        self.creates, self.deletes = 0, []
        self.post = "success"
        self.delete = "success"
        self.inspection_fails = False
        self.commands = {}
        self.command_posts = 0
        self.command_post = "success"
        self.command_inspection_fails = False

    def resource(self, username, identifier="db-user-synthetic", schema=accounts.SCHEMA):
        return {"id": identifier, "attributes": {"username": username, "type": "read_only", "status": "available"},
                "relationships": {"database": {"data": {"type": "databases", "id": accounts.CLUSTER}},
                                  "databases": {"data": [{"type": "databaseSchemas", "id": schema}]}}}

    def __call__(self, method, path, payload=None):
        if path.startswith("/commands/") or path.startswith("/environments/"):
            if method == "POST":
                intent = json.loads(self.journal.read_text())["command"]
                assert intent == {"id": None, "phase": "submitting",
                                  "sha256": hashlib.sha256(payload["command"].encode()).hexdigest()}
                self.command_posts += 1
                resource = {"id": "comm-synthetic", "attributes": {"command": payload["command"],
                            "status": "command.success", "finished_at": "2026-12-01T00:00:00Z", "exit_code": 0},
                            "relationships": {"environment": {"data": {"id": runtime.ENVIRONMENT}}}}
                if self.command_post != "lost-hidden":
                    self.commands[resource["id"]] = resource
                if self.command_post.startswith("lost"):
                    raise accounts.ApiError()
                return {"data": copy.deepcopy(resource)}
            if self.command_inspection_fails:
                raise accounts.ApiError(503)
            if path.startswith("/environments/"):
                return {"data": copy.deepcopy(list(self.commands.values())), "links": {"next": None}}
            identifier = path.split("?")[0].rsplit("/", 1)[1]
            if identifier not in self.commands:
                raise accounts.ApiError(404)
            return {"data": copy.deepcopy(self.commands[identifier])}
        if method == "POST":
            intent = json.loads(self.journal.read_text())
            assert intent["phase"] == "creating" and intent["username"] == payload["username"]
            assert payload["type"] == "read_only" and payload["databases"] == [accounts.SCHEMA]
            self.creates += 1
            if self.post != "lost-before-visible":
                resource = self.resource(payload["username"], schema="foreign-schema" if self.post == "wrong-scope" else accounts.SCHEMA)
                self.records[resource["id"]] = resource
            if self.post.startswith("lost"):
                raise accounts.ApiError()
            result = copy.deepcopy(resource)
            result["attributes"]["password"] = "one-time-private-value"
            if self.post == "sparse-post":
                result.pop("relationships")
            return {"data": result}
        if method == "DELETE":
            intent = json.loads(self.journal.read_text())
            identifier = path.rsplit("/", 1)[1]
            assert intent["phase"] == "cleanup_pending" and intent["user_id"] == identifier
            self.deletes.append(identifier)
            if self.delete != "lost-not-deleted":
                self.records.pop(identifier, None)
            if self.delete.startswith("lost"):
                raise accounts.ApiError()
            return None
        if self.inspection_fails:
            raise accounts.ApiError(503)
        if path.split("?")[0].endswith("/users"):
            return {"data": copy.deepcopy(list(self.records.values())), "links": {"next": None}}
        identifier = path.split("?")[0].rsplit("/", 1)[1]
        if identifier not in self.records:
            raise accounts.ApiError(404)
        return {"data": copy.deepcopy(self.records[identifier])}


class AccountLifecycleTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(dir=SPOOL)
        self.addCleanup(self.directory.cleanup)
        self.journal = Path(self.directory.name) / "lifecycle.json"
        self.api = FakeCloud(self.journal)
        self.owner = accounts.CloudAccounts(self.journal, self.api, allow_create=True)

    def test_success_and_body_failure_preserve_only_nonsecret_intent_and_delete_exact_user(self):
        unrelated = self.api.resource("other_user", "db-user-unrelated")
        self.api.records[unrelated["id"]] = unrelated
        for failing, shape in [(False, "success"), (True, "success"), (False, "sparse-post")]:
            self.api.post = shape
            try:
                with self.owner.reader() as reader:
                    self.assertEqual(reader["password"], "one-time-private-value")
                    self.assertNotIn(reader["password"], self.journal.read_text())
                    self.assertEqual(set(self.owner.load()), {"run", "username", "schema", "cluster", "user_id", "phase", "command"})
                    self.assertEqual(self.journal.stat().st_mode & 0o777, 0o600)
                    if failing:
                        raise accounts.CopyError("Synthetic body failure")
            except accounts.CopyError:
                self.assertTrue(failing)
            self.assertEqual(self.owner.load()["phase"], "closed")
            self.assertEqual(self.api.records, {unrelated["id"]: unrelated})
        self.assertEqual(self.api.deletes, ["db-user-synthetic"] * 3)

    def test_lost_post_response_is_inspected_and_cleaned_without_retry_or_password_recovery(self):
        self.api.post = "lost-after-created"
        with self.assertRaises(accounts.ApiError):
            with self.owner.reader():
                self.fail("Lost one-time password must never be yielded")
        self.assertEqual(self.api.creates, 1)
        self.assertEqual(self.api.deletes, ["db-user-synthetic"])
        self.assertEqual(self.owner.load()["phase"], "closed")

    def test_unverifiable_post_blocks_new_creation_and_restart_reconciles_exact_late_user(self):
        self.api.post = "lost-before-visible"
        with self.assertRaises(accounts.CopyError):
            with self.owner.reader():
                self.fail("Unknown creation accepted")
        state = self.owner.load()
        self.assertEqual(state["phase"], "cleanup_pending")
        with self.assertRaises(accounts.CopyError):
            with self.owner.reader():
                self.fail("Second account created before cleanup")
        self.assertEqual(self.api.creates, 1)
        resource = self.api.resource(state["username"])
        self.api.records[resource["id"]] = resource
        accounts.CloudAccounts(self.journal, self.api).reconcile()
        self.assertEqual(self.owner.load()["phase"], "closed")
        self.assertEqual(self.api.records, {})

    def test_lost_delete_response_verifies_absence_without_blind_retry(self):
        self.api.delete = "lost-after-deleted"
        with self.owner.reader():
            pass
        self.assertEqual(self.api.deletes, ["db-user-synthetic"])
        self.assertEqual(self.owner.load()["phase"], "closed")

    def test_unverifiable_delete_remains_pending_and_prevents_creation_until_reconciled(self):
        self.api.delete = "lost-not-deleted"
        with patch.object(accounts.time, "monotonic", side_effect=[0, 0, 31]), self.assertRaises(accounts.CopyError):
            with self.owner.reader():
                pass
        self.assertEqual(self.api.deletes, ["db-user-synthetic"])
        self.assertEqual(self.owner.load()["phase"], "cleanup_pending")
        with self.assertRaises(accounts.CopyError):
            with self.owner.reader():
                self.fail("Cleanup-pending must block creation")
        self.assertEqual(self.api.creates, 1)
        self.api.delete = "success"
        accounts.CloudAccounts(self.journal, self.api).reconcile()
        self.assertEqual(self.owner.load()["phase"], "closed")

    def test_scope_mismatch_never_deletes_user_or_retries_creation(self):
        self.api.post = "wrong-scope"
        with self.assertRaises(accounts.CopyError):
            with self.owner.reader():
                self.fail("Wrong scope accepted")
        self.assertEqual(self.api.deletes, [])
        self.assertEqual(self.api.creates, 1)
        self.assertEqual(self.owner.load()["phase"], "cleanup_pending")

    def test_inspection_outage_leaves_cleanup_pending_across_restart(self):
        with self.assertRaises(accounts.ApiError):
            with self.owner.reader():
                self.api.inspection_fails = True
        self.assertEqual(self.owner.load()["phase"], "cleanup_pending")
        with self.assertRaises(accounts.ApiError):
            accounts.CloudAccounts(self.journal, self.api).reconcile()
        self.assertEqual(self.api.deletes, [])
        self.api.inspection_fails = False
        accounts.CloudAccounts(self.journal, self.api).reconcile()
        self.assertEqual(self.api.deletes, ["db-user-synthetic"])
        self.assertEqual(self.owner.load()["phase"], "closed")

    def test_preexisting_username_is_never_created_or_deleted(self):
        run = accounts.uuid.UUID("57295729-1234-4567-89ab-123456789abc")
        resource = self.api.resource("copy_ro_" + str(run).replace("-", "")[:24])
        self.api.records[resource["id"]] = resource
        with patch.object(accounts.uuid, "uuid4", return_value=run), self.assertRaises(accounts.CopyError):
            with self.owner.reader():
                self.fail("Preexisting account was yielded")
        self.assertEqual(self.api.creates, 0)
        self.assertEqual(self.api.deletes, [])
        self.assertEqual(self.api.records, {resource["id"]: resource})

    def test_completed_command_revokes_after_execution_and_journal_has_no_command_payload(self):
        command = "python3 -c 'synthetic command-private-control-5729'"
        with self.owner.reader():
            identifier = self.owner.start_command(command)
            self.assertEqual(identifier, "comm-synthetic")
            self.assertNotIn("command-private-control-5729", self.journal.read_text())
            self.owner.wait_command()
            self.assertEqual(self.api.deletes, [])
        self.assertEqual(self.api.deletes, ["db-user-synthetic"])
        self.assertEqual(self.owner.load()["command"]["phase"], "terminal")
        self.assertEqual(self.owner.load()["phase"], "closed")

    def test_account_absence_alone_cannot_close_active_remote_execution(self):
        with self.assertRaises(accounts.CopyError):
            with self.owner.reader():
                self.owner.start_command("synthetic-only-command")
                attributes = self.api.commands["comm-synthetic"]["attributes"]
                attributes.update(status="command.running", finished_at=None, exit_code=None)
        self.assertEqual(self.api.records, {})
        self.assertEqual(self.owner.load()["phase"], "cleanup_pending")
        with self.assertRaises(accounts.CopyError):
            accounts.CloudAccounts(self.journal, self.api).reconcile()
        with self.assertRaises(accounts.CopyError):
            with self.owner.reader():
                self.fail("Running remote command allowed another source user")
        self.assertEqual(self.api.creates, 1)
        attributes.update(status="command.failure", finished_at="2026-12-01T00:00:01Z", exit_code=1)
        accounts.CloudAccounts(self.journal, self.api).reconcile()
        self.assertEqual(self.owner.load()["phase"], "closed")
        self.assertEqual(self.api.deletes, ["db-user-synthetic"])

    def test_lost_command_submit_response_reconciles_exact_hash_without_retry(self):
        self.api.command_post = "lost-created"
        with self.assertRaises(accounts.ApiError):
            with self.owner.reader():
                self.owner.start_command("synthetic-exact-hash-control-5729")
        self.assertEqual(self.api.command_posts, 1)
        self.assertEqual(self.owner.load()["command"]["id"], "comm-synthetic")
        self.assertEqual(self.owner.load()["phase"], "closed")

    def test_unknown_command_submit_and_inspection_outage_block_lifecycle(self):
        self.api.command_post = "lost-hidden"
        with self.assertRaises(accounts.CopyError):
            with self.owner.reader():
                self.owner.start_command("synthetic-unknown-command")
        self.assertEqual(self.api.records, {})
        self.assertEqual(self.owner.load()["phase"], "cleanup_pending")
        self.assertIsNone(self.owner.load()["command"]["id"])
        self.api.command_inspection_fails = True
        with self.assertRaises(accounts.ApiError):
            accounts.CloudAccounts(self.journal, self.api).reconcile()
        self.assertEqual(self.owner.load()["phase"], "cleanup_pending")
        self.assertEqual(self.api.command_posts, 1)
        with self.assertRaises(accounts.CopyError):
            with self.owner.reader():
                self.fail("Unknown remote execution allowed another account")
        self.assertEqual(self.api.creates, 1)

    def test_terminal_command_requires_both_success_status_and_zero_exit(self):
        for status, code in [("command.success", 1), ("command.failure", 0)]:
            with self.subTest(status=status, code=code), self.assertRaises(accounts.CopyError):
                with self.owner.reader():
                    self.owner.start_command("synthetic-failed-command")
                    self.api.commands["comm-synthetic"]["attributes"].update(status=status, exit_code=code)
                    self.owner.wait_command()
        self.assertEqual(self.owner.load()["phase"], "closed")
        self.assertEqual(self.api.deletes, ["db-user-synthetic", "db-user-synthetic"])

    def test_disabled_creation_and_concurrent_owner_make_no_extra_accounts(self):
        with self.assertRaisesRegex(accounts.CopyError, "execution is disabled"):
            cloud_copy.copy_to_cloud(self.owner, "synthetic-only-key")
        with self.assertRaises(accounts.CopyError):
            with accounts.CloudAccounts(self.journal, self.api).reader():
                pass
        self.assertEqual(self.api.creates, 0)
        with self.owner.reader():
            with self.assertRaises(accounts.CopyError):
                with accounts.CloudAccounts(self.journal, self.api, allow_create=True).reader():
                    pass
        self.assertEqual(self.api.creates, 1)
        self.assertEqual(self.owner.load()["phase"], "closed")

    def test_sender_termination_unwinds_exact_account_ownership(self):
        with patch.object(runtime, "PRODUCTION_COPY_ENABLED", True), patch.object(
                cloud_copy, "copy_command", side_effect=lambda *_: signal.raise_signal(signal.SIGTERM)):
            with self.assertRaisesRegex(accounts.CopyError, "deadline exceeded"):
                cloud_copy.copy_to_cloud(self.owner, "synthetic-only-key")
        self.assertEqual(self.api.deletes, ["db-user-synthetic"])
        self.assertEqual(self.api.command_posts, 0)
        self.assertEqual(self.owner.load()["phase"], "closed")


if __name__ == "__main__":
    unittest.main(verbosity=2)
