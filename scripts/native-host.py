"""Register the unpacked extension in an explicitly selected Chromium profile root."""
import hashlib
import json
from pathlib import Path
import shlex
import sys

project = Path(__file__).resolve().parents[1]
runtime, profile = (Path(p).resolve() for p in sys.argv[1:])
digest = hashlib.sha256(bytes(project / 'extension')).hexdigest()[:32]
extension = digest.translate(str.maketrans("0123456789abcdef", "abcdefghijklmnop"))
bridge = runtime / "bridge"
bridge.write_text("#!/bin/sh\nexec " + shlex.join([
    str(project / 'target/debug/akbuzat'), 'native', str(runtime)]) + "\n")
bridge.chmod(0o700)
hosts = profile / 'NativeMessagingHosts'
hosts.mkdir(parents=True, exist_ok=True)
manifest = dict(name="org.akbuzat.bridge", description="Akbuzat tab snapshots",
                path=str(bridge), type="stdio",
                allowed_origins=[f"chrome-extension://{extension}/"])
(hosts / 'org.akbuzat.bridge.json').write_text(json.dumps(manifest, indent=2))
