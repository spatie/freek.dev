"""Build one self-contained Cloud command. Credentials appear only inside its envelope."""

import base64
import dataclasses
import hashlib
import importlib.metadata
import io
import json
from pathlib import Path
import shlex
import zipfile
import zlib

import copy_credentials
import cloud_copy_runtime
import pymysql
from copy_preview import CopyError, time_limit


def copy_to_cloud(owner, test_key):
    if not cloud_copy_runtime.PRODUCTION_COPY_ENABLED:
        raise CopyError("Production copy execution is disabled")
    with time_limit(1100), owner.reader() as reader:
        identifier = owner.start_command(copy_command(reader, test_key))
        owner.wait_command()
    return identifier


def copy_command(reader, test_key):
    source = cloud_copy_runtime.CloudSource("freek_dev", reader["user"], reader["password"],
                                          cloud_copy_runtime.SOURCE_HOST, 3306)
    source.validate()
    return command({"environment": cloud_copy_runtime.ENVIRONMENT,
                    "app_url": cloud_copy_runtime.APP_URL, "mode": "copy",
                    "source": dataclasses.asdict(source)}, test_key)


def command(payload, test_key):
    if importlib.metadata.version("PyMySQL") != "1.1.2":
        raise ValueError("Install the pinned copy requirements")
    # Zipimport reads this pure-Python dependency directly from an anonymous memfd.
    # The Cloud command neither installs packages nor needs a second pod's filesystem.
    archive = io.BytesIO()
    package = Path(pymysql.__file__).parent
    with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as output:
        for file in sorted(package.rglob("*.py")):
            output.writestr("pymysql/" + str(file.relative_to(package)), file.read_bytes())
    modules = {}
    for name in ["copy_credentials", "copy_preview", "cloud_copy_runtime"]:
        modules[name] = Path(__file__).with_name(name + ".py").read_text()
    bundled = base64.b64encode(zlib.compress(json.dumps(modules).encode())).decode()
    dependency = base64.b64encode(archive.getvalue()).decode()
    digest = hashlib.sha256(archive.getvalue()).hexdigest()
    envelope = copy_credentials.seal(payload, test_key)
    bootstrap = f'''
import base64,hashlib,json,os,sys,types,zlib
dependency=base64.b64decode({dependency!r},validate=True)
if hashlib.sha256(dependency).hexdigest()!={digest!r}: raise SystemExit("Dependency integrity rejected")
fd=os.memfd_create("pymysql-1.1.2",os.MFD_CLOEXEC)
os.fchmod(fd,0o600)
os.write(fd,dependency)
sys.path.insert(0,f"/proc/self/fd/{{fd}}")
modules=json.loads(zlib.decompress(base64.b64decode({bundled!r},validate=True)))
for name in ["copy_credentials","copy_preview","cloud_copy_runtime"]:
    module=types.ModuleType(name)
    module.__file__="/embedded/"+name+".py"
    sys.modules[name]=module
    exec(compile(modules[name],module.__file__,"exec"),module.__dict__)
try:
    sys.modules["cloud_copy_runtime"].main({envelope!r})
finally:
    os.close(fd)
'''
    result = "python3 -c " + shlex.quote(bootstrap)
    if len(result) > 150000:
        raise ValueError("Cloud command exceeds API limit")
    return result
