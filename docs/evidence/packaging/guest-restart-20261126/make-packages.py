# ABOUTME: Create two schema-2 synthetic packages using the repository's minimal ELF parser fixture.
# ABOUTME: Keep real provenance for the source fixture and never run the synthetic products.
import hashlib
import json
from pathlib import Path
import subprocess
import sys


def sha(data):
    return hashlib.sha256(data).hexdigest()


template, destination, harness = sys.argv[1:]
work = Path(destination).resolve()
work.mkdir(exist_ok=False)
fixture = 'crates/earph-harness/tests/support/package_fixture.rs'
source = subprocess.check_output(['git', 'archive', '3a390fc49095ab112056fcf7ad7b8e2174d6d84e', fixture])
(work/'fixture-source.tar').write_bytes(source)
for version in ['v1', 'v2']:
    root = work/version
    root.mkdir()
    request = json.loads(Path(template).read_text())
    declared = json.loads(Path(request['build_record']).read_text())
    declared.update(source_commit=None, source_archive_sha256=sha(source), rustc_version=None)
    (root/'declared.json').write_text(json.dumps(declared))
    request['build_record'] = str(root/'declared.json')
    request['linux_final_prefix'] = '/disk/operator/prefix'
    for product in ['engine', 'desktop', 'player', 'credential_helper']:
        name = version + '-' + product
        payload = bytearray(64)
        payload[:7] = bytes.fromhex('7f454c46020101')
        for offset, value, length in [(16,2,2), (18,62,2), (20,1,4), (24,0x400000,8), (52,64,2)]:
            payload[offset:offset+length] = value.to_bytes(length,'little')
        payload.extend(name.encode())
        path = root/name
        path.write_bytes(payload)
        path.chmod(0o755)
        request[product] = dict(path=str(path), byte_length=len(payload), sha256=sha(payload))
    request_file = root/'request.json'
    request_file.write_text(json.dumps(request))
    for args in [['package-build','--request',request_file,'--output',root/'candidate'],
                 ['package-verify','--package',root/'candidate']]:
        subprocess.run([harness,*args],check=True)
