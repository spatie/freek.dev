"""Existing test-APP_KEY envelope, transferred from the coordinator's Cloud probe."""

import base64
import hmac
import json
import os
import subprocess
import time


CONTEXT = b"freek-dev-isolated-copy-v1"
LIMIT = 128 * 1024


def derived_keys(app_key):
    raw = base64.b64decode(app_key[7:], validate=True) if app_key.startswith("base64:") else app_key.encode()
    if len(raw) < 32:
        raise ValueError("Test application key is too short")
    return tuple(hmac.digest(raw, CONTEXT + label, "sha256") for label in [b"encryption", b"authentication"])


def crypt(data, password, decrypt=False):
    descriptor = os.memfd_create("disposable-envelope-passphrase", os.MFD_CLOEXEC)
    try:
        os.fchmod(descriptor, 0o600)
        os.write(descriptor, base64.b64encode(password) + b"\n")
        os.lseek(descriptor, 0, os.SEEK_SET)
        command = ["openssl", "enc", "-aes-256-cbc", "-pbkdf2", "-iter", "200000", "-pass", f"fd:{descriptor}"]
        if decrypt:
            command.append("-d")
        result = subprocess.run(command, input=data, capture_output=True, pass_fds=(descriptor,), timeout=15)
        if result.returncode:
            raise ValueError("Envelope decryption or encryption failed")
        return result.stdout
    finally:
        os.close(descriptor)


def seal(payload, app_key):
    encryption, authentication = derived_keys(app_key)
    plaintext = json.dumps({"expires": int(time.time()) + 900, "payload": payload}).encode()
    if len(plaintext) > LIMIT // 2:
        raise ValueError("Envelope payload exceeds limit")
    ciphertext = crypt(plaintext, encryption)
    tag = hmac.digest(authentication, CONTEXT + ciphertext, "sha256")
    return base64.b64encode(tag + ciphertext).decode()


def unseal(envelope, app_key):
    if not isinstance(envelope, str) or len(envelope) > LIMIT:
        raise ValueError("Envelope exceeds limit")
    encryption, authentication = derived_keys(app_key)
    encoded = base64.b64decode(envelope, validate=True)
    tag, ciphertext = encoded[:32], encoded[32:]
    if not hmac.compare_digest(tag, hmac.digest(authentication, CONTEXT + ciphertext, "sha256")):
        raise ValueError("Envelope authentication failed")
    decoded = json.loads(crypt(ciphertext, encryption, decrypt=True))
    if (set(decoded) != {"expires", "payload"} or type(decoded["expires"]) is not int
            or not time.time() < decoded["expires"] <= time.time() + 900):
        raise ValueError("Envelope expiry rejected")
    return decoded["payload"]
