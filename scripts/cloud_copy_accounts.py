"""Exact-user Cloud lifecycle with a durable nonsecret cleanup journal."""

import contextlib
import fcntl
import hashlib
import json
import os
from pathlib import Path
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid

from copy_preview import CopyError
from cloud_copy_runtime import ENVIRONMENT


CLUSTER = "db-a2e4b5ec-f387-449e-a689-09bd199063af"
SCHEMA = "db-schema-a2e4b637-4d3a-4e9c-81ee-5208175584a2"


class ApiError(CopyError):
    def __init__(self, status=None):
        self.status = status
        super().__init__("Cloud API outcome requires inspection" + (f" (HTTP {status})" if status else ""))


def request(method, path, payload=None):
    call = urllib.request.Request(
        "https://cloud.laravel.com/api" + path,
        data=json.dumps(payload).encode() if payload is not None else None,
        headers={"Accept": "application/json", "Content-Type": "application/json",
                 "User-Agent": "freek-dev-private-copy",
                 "Authorization": "Bearer " + os.environ["LARAVEL_CLOUD_TOKEN"]}, method=method,
    )
    try:
        with urllib.request.urlopen(call, timeout=30) as response:
            body = response.read(4 * 1024 * 1024 + 1)
            if len(body) > 4 * 1024 * 1024:
                raise ApiError()
            return json.loads(body) if body else None
    except urllib.error.HTTPError as error:
        raise ApiError(error.code) from None
    except (urllib.error.URLError, TimeoutError, ValueError):
        raise ApiError() from None


class CloudAccounts:
    def __init__(self, journal, api=request, allow_create=False):
        self.journal, self.api, self.allow_create = Path(journal), api, allow_create
        self.base = f"/databases/clusters/{CLUSTER}/users"
        self._state = None

    @contextlib.contextmanager
    def ownership(self):
        descriptor = os.open(str(self.journal) + ".lock", os.O_CREAT | os.O_RDWR, 0o600)
        try:
            try:
                fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                raise CopyError("Another owner holds the account lifecycle") from None
            yield
        finally:
            os.close(descriptor)

    def save(self, state):
        if set(state) != {"run", "username", "schema", "cluster", "user_id", "phase", "command"}:
            raise CopyError("Nonsecret journal fields rejected")
        command = state["command"]
        if command is not None and (set(command) != {"sha256", "id", "phase"}
                or len(command["sha256"]) != 64
                or any(character not in "0123456789abcdef" for character in command["sha256"])
                or command["phase"] not in {"submitting", "running", "terminal"}):
            raise CopyError("Nonsecret command intent rejected")
        with tempfile.NamedTemporaryFile(dir=self.journal.parent, delete=False) as file:
            temporary = Path(file.name)
            try:
                file.write(json.dumps(state, sort_keys=True).encode())
                file.flush()
                os.fsync(file.fileno())
                os.replace(temporary, self.journal)
                directory = os.open(self.journal.parent, os.O_RDONLY | os.O_DIRECTORY)
                try:
                    os.fsync(directory)
                finally:
                    os.close(directory)
            finally:
                temporary.unlink(missing_ok=True)

    def load(self):
        if not self.journal.exists():
            return None
        state = json.loads(self.journal.read_text())
        run = str(uuid.UUID(state["run"]))
        if (state["run"] != run or state["username"] != "copy_ro_" + run.replace("-", "")[:24]
                or state["cluster"] != CLUSTER or state["schema"] != SCHEMA
                or state["phase"] not in {"creating", "owned", "cleanup_pending", "closed"}):
            raise CopyError("Account journal identity rejected")
        return state

    def matching(self, resource, state):
        attributes = resource["attributes"]
        relationships = resource["relationships"]
        return (attributes["username"] == state["username"] and attributes["type"] == "read_only"
                and relationships["database"]["data"]["id"] == state["cluster"]
                and relationships["databases"]["data"] == [{"type": "databaseSchemas", "id": state["schema"]}]
                and (state["user_id"] is None or resource["id"] == state["user_id"]))

    def find(self, state):
        matches = []
        for page in range(1, 101):
            response = self.api("GET", self.base + f"?include=database,databases&page={page}")
            for resource in response["data"]:
                if resource["attributes"]["username"] == state["username"]:
                    if not self.matching(resource, state):
                        raise CopyError("Exact username has unexpected scope; cleanup blocked")
                    matches.append(resource)
            if not response.get("links", {}).get("next"):
                if len(matches) > 1:
                    raise CopyError("Ambiguous exact account matches")
                return matches[0] if matches else None
        raise CopyError("Account inventory exceeded pagination limit")

    def inspect(self, state):
        if state["user_id"] is None:
            return self.find(state)
        try:
            resource = self.api("GET", self.base + "/" + urllib.parse.quote(state["user_id"], safe="")
                                + "?include=database,databases")["data"]
        except ApiError as error:
            if error.status == 404:
                return self.find(state)
            raise
        if not self.matching(resource, state):
            raise CopyError("Exact account ID has unexpected identity; cleanup blocked")
        return resource

    def inspect_command(self, state):
        command = state["command"]
        resource = None
        if command["id"] is not None:
            try:
                resource = self.api("GET", "/commands/" + urllib.parse.quote(command["id"], safe="")
                                    + "?include=environment")["data"]
            except ApiError as error:
                if error.status != 404:
                    raise
        if resource is None:
            matches = []
            for page in range(1, 101):
                response = self.api("GET", f"/environments/{ENVIRONMENT}/commands?include=environment&page={page}")
                matches.extend(item for item in response["data"]
                               if hashlib.sha256(item["attributes"]["command"].encode()).hexdigest() == command["sha256"])
                if not response.get("links", {}).get("next"):
                    break
            else:
                raise CopyError("Command inventory exceeded pagination limit")
            if len(matches) != 1:
                raise CopyError("Exact command outcome remains unverified; creation blocked")
            resource = matches[0]
        attributes = resource["attributes"]
        if (hashlib.sha256(attributes["command"].encode()).hexdigest() != command["sha256"]
                or resource["relationships"]["environment"]["data"]["id"] != ENVIRONMENT
                or (command["id"] is not None and resource["id"] != command["id"])):
            raise CopyError("Exact command identity rejected")
        command["id"] = resource["id"]
        terminal = attributes["status"] in {"command.success", "command.failure"} and attributes["finished_at"]
        command["phase"] = "terminal" if terminal else "running"
        self.save(state)
        return resource

    def start_command(self, command):
        state = self._state
        if state is None or state["phase"] != "owned" or state["command"] is not None:
            raise CopyError("A command requires exclusive account ownership and cannot be retried")
        if not isinstance(command, str) or len(command) > 150000:
            raise CopyError("Cloud command size rejected")
        state["command"] = {"sha256": hashlib.sha256(command.encode()).hexdigest(), "id": None, "phase": "submitting"}
        self.save(state)
        resource = self.api("POST", f"/environments/{ENVIRONMENT}/commands", {"command": command})["data"]
        state["command"].update({"id": resource["id"], "phase": "running"})
        self.save(state)
        return resource["id"]

    def wait_command(self):
        state = self._state
        if state is None or state["command"] is None:
            raise CopyError("No exclusively owned command to inspect")
        deadline = time.monotonic() + 960
        while True:
            attributes = self.inspect_command(state)["attributes"]
            if state["command"]["phase"] == "terminal":
                if attributes["status"] != "command.success" or attributes["exit_code"] != 0:
                    raise CopyError("Cloud copy command failed; no command output logged")
                return
            if time.monotonic() >= deadline:
                raise CopyError("Remote completion unverified; cleanup remains pending")
            time.sleep(5)

    def cleanup_owned(self, state):
        state["phase"] = "cleanup_pending"
        self.save(state)
        resource = self.inspect(state)
        if resource is None and state["user_id"] is None:
            raise CopyError("Create outcome is unverified; cleanup intent retained and creation blocked")
        if resource and resource["attributes"]["status"] != "deleted":
            state["user_id"] = resource["id"]
            self.save(state)
            try:
                self.api("DELETE", self.base + "/" + urllib.parse.quote(state["user_id"], safe=""))
            except ApiError:
                # A lost DELETE response is not permission to issue another DELETE.
                pass
            deadline = time.monotonic() + 30
            while True:
                resource = self.inspect(state)
                if resource is None or resource["attributes"]["status"] == "deleted":
                    break
                if time.monotonic() >= deadline:
                    raise CopyError("Exact user removal unverified; further creation blocked")
                time.sleep(1)
        if state["command"] is not None and state["command"]["phase"] != "terminal":
            self.inspect_command(state)
            if state["command"]["phase"] != "terminal":
                raise CopyError("Remote command still active; cleanup remains pending")
        state["phase"] = "closed"
        self.save(state)

    def reconcile(self):
        with self.ownership():
            state = self.load()
            if state and state["phase"] != "closed":
                self.cleanup_owned(state)

    @contextlib.contextmanager
    def reader(self):
        if not self.allow_create:
            raise CopyError("Production account creation is not enabled")
        with self.ownership():
            previous = self.load()
            if previous and previous["phase"] != "closed":
                raise CopyError("Pending exact-user cleanup blocks account creation")
            run = str(uuid.uuid4())
            state = {"run": run, "username": "copy_ro_" + run.replace("-", "")[:24], "schema": SCHEMA,
                     "cluster": CLUSTER, "user_id": None, "phase": "creating", "command": None}
            if self.find(state):
                raise CopyError("Refusing a pre-existing exact username")
            self.save(state)
            self._state = state
            try:
                resource = self.api("POST", self.base, {"username": state["username"],
                                    "type": "read_only", "databases": [SCHEMA]})["data"]
                if (resource["attributes"]["username"] != state["username"]
                        or resource["attributes"]["type"] != "read_only"):
                    raise CopyError("Created account identity rejected")
                state.update({"user_id": resource["id"], "phase": "owned"})
                self.save(state)
                password = resource["attributes"].pop("password", None)
                if not isinstance(password, str) or not password:
                    raise CopyError("One-time source password is absent")
                # Creation may omit relationships; inspect the exact ID with includes.
                resource = self.inspect(state)
                if resource is None:
                    raise CopyError("Temporary source account disappeared")
                deadline = time.monotonic() + 60
                while resource["attributes"]["status"] != "available":
                    if resource["attributes"]["status"] not in {"creating"} or time.monotonic() >= deadline:
                        raise CopyError("Temporary source account did not become ready")
                    time.sleep(1)
                    resource = self.inspect(state)
                    if resource is None:
                        raise CopyError("Temporary source account disappeared")
                yield {"user": state["username"], "password": password, "user_id": state["user_id"]}
            finally:
                try:
                    self.cleanup_owned(state)
                finally:
                    self._state = None
