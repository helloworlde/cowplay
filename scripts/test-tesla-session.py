#!/usr/bin/env python3
"""Run the production Tesla session against a synthetic BlueZ/vehicle peer.
Reuses the workspace's locked, already-declared Rust dependencies; adds no packages.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

root = Path(__file__).resolve().parent.parent
target = Path(os.environ.get("CARGO_TARGET_DIR", root / "target")).resolve()
result = subprocess.run(["cargo", "test", "--workspace", "--locked", "--no-run", "--message-format=json", "--target-dir", str(target)], cwd=root, text=True, stdout=subprocess.PIPE, check=False)
libs = {}
dependency_dirs = set()
for line in result.stdout.splitlines():
    item = json.loads(line)
    if item.get("reason") == "compiler-message" and item.get("message", {}).get("rendered"):
        print(item["message"]["rendered"], file=sys.stderr, end="")
    if item.get("reason") == "compiler-artifact":
        for filename in item.get("filenames", []):
            if filename.endswith(".rlib"):
                libs[item["target"]["name"]] = filename
            if filename.endswith((".rlib", ".so", ".dylib")):
                dependency_dirs.add(Path(filename).parent)
result.check_returncode()
with tempfile.TemporaryDirectory(prefix="cowplay-tesla-peer-") as temporary:
    binary = Path(temporary) / "tesla-session-peer"
    command = ["rustc", "--edition=2024", str(root / "scripts/fixtures/tesla-session-peer.rs"), "--crate-name", "tesla_session_peer", "-o", str(binary)]
    for directory in sorted(dependency_dirs):
        command += ["-L", "dependency=" + str(directory)]
    for name in ["cowplay", "f50_core", "f50_server", "zbus", "tokio", "sha1", "sha2", "p256", "ring", "tempfile"]:
        command += ["--extern", name + "=" + libs[name]]
    subprocess.run(command, cwd=root, check=True)
    subprocess.run([str(binary)], cwd=root, check=True)
