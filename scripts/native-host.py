"""Prepare a Chromium native host. Never modifies the Windows registry."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import shutil

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("runtime", type=Path)
parser.add_argument("profile", type=Path, help="Chromium user data directory")
parser.add_argument("--extension-id", help="ID shown by chrome://extensions")
args = parser.parse_args()
project = Path(__file__).resolve().parents[1]
runtime = args.runtime.resolve(strict=True)
extension = args.extension_id
if not extension and os.name != "nt":
    digest = hashlib.sha256(bytes(project / 'apps/extension')).hexdigest()[:32]
    extension = digest.translate(str.maketrans("0123456789abcdef", "abcdefghijklmnop"))
if not extension or not re.fullmatch("[a-p]{32}", extension):
    parser.error("provide --extension-id from chrome://extensions")

if os.name == "nt":
    bridge = runtime / "akbuzat-native.exe"
    shutil.copyfile(project / "target/debug/akbuzat.exe", bridge)
else:
    bridge = runtime / "bridge"
    bridge.write_text("#!/bin/sh\nexec " + shlex.join([
        str(project / 'target/debug/akbuzat'), 'native', str(runtime)]) + "\n")
    bridge.chmod(0o700)

hosts = args.profile.resolve() / 'NativeMessagingHosts'
hosts.mkdir(parents=True, exist_ok=True)
manifest = dict(name="org.akbuzat.bridge", description="Akbuzat tab snapshots",
                path=str(bridge), type="stdio",
                allowed_origins=[f"chrome-extension://{extension}/"])
path = hosts / 'org.akbuzat.bridge.json'
path.write_text(json.dumps(manifest, indent=2), encoding="utf-8")
if os.name == "nt":
    print("Set the default REG_SZ value of the browser's NativeMessagingHosts"
          " subkey org.akbuzat.bridge to", path)
