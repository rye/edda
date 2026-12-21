#!/usr/bin/env python3
"""Enter the tunnel runtime key locally, without echoing or printing it."""
import getpass
import hashlib
import os
from pathlib import Path
from state_root import state_root
import sys

root = Path(__file__).resolve().parent.parent
destination = state_root(root) / "cloud-tunnel/runtime.key"
rotation = destination.with_name("rotate-required.sha256")
if not sys.stdin.isatty():
    raise SystemExit("Run this command in your own terminal; do not send the key through chat.")
os.umask(0o077)
destination.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
os.chmod(destination.parent, 0o700)
key = getpass.getpass("OpenAI tunnel runtime key (hidden): ").strip()
if not key or len(key) > 4096 or any(c.isspace() for c in key):
    raise SystemExit("Key was empty or invalid; nothing saved.")
if rotation.exists() and hashlib.sha256(key.encode()).hexdigest() == rotation.read_text().strip():
    raise SystemExit("That key was revoked. Enter a newly created key; nothing saved.")
temporary = destination.with_suffix(".tmp")
with open(temporary, "w", opener=lambda path, flags: os.open(path, flags, 0o600)) as output:
    output.write(key + "\n")
os.chmod(temporary, 0o600)
os.replace(temporary, destination)
rotation.unlink(missing_ok=True)
print("Runtime key saved privately. Tell Codex it is ready; do not paste it into chat.")
