# ABOUTME: Reset one disposable QEMU guest after its installer reaches a verified activation point.
# ABOUTME: Create a fresh exclusive raw image and use only the guest's private control socket.
import hashlib
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import sys
import time

if not __debug__:
    raise SystemExit("The guest qualification requires enabled assertions.")

stage = Path(sys.argv[1]).resolve()
trial = stage / sys.argv[2]
assert trial.parent == stage and re.fullmatch(r"[a-z0-9-]{1,20}",trial.name)
trial.mkdir(mode=0o700)
disk = trial/"disk.raw"
with disk.open("xb") as output:
    output.write(b"EARPH-NEW-EXT4!!")
    output.truncate(128 * 1024 * 1024)
    output.flush()
    os.fsync(output.fileno())
serial = trial/"serial.log"
def wait_for(pred, message):
    until = time.monotonic() + 60
    while time.monotonic() < until:
        if pred():
            return
        if proc.poll() is not None:
            raise RuntimeError(f"guest exited before {message}")
        time.sleep(0.05)
    raise TimeoutError(message)

args = ["taskset","-c","7","qemu-system-x86_64","-machine","q35,accel=kvm","-cpu","host,vmx=off,svm=off",
        "-smp","1","-m","640M","-nodefaults","-no-user-config","-display","none","-monitor","none",
        "-parallel","none","-nic","none","-serial","file:serial.log","-qmp","unix:control.sock,server=on,wait=off",
        "-drive","if=none,id=private-disk,file=disk.raw,format=raw,cache=none,aio=threads",
        "-device","virtio-blk-pci,drive=private-disk,serial=EARPHRESTARTLAB",
        "-kernel",str(stage/"vmlinuz"),"-initrd",str(stage/"initramfs.cpio.gz"),
        "-append","console=ttyS0 quiet panic=-1 rdinit=/init"]
packets = []
with (trial/"qemu.log").open("x") as log, socket.socket(socket.AF_UNIX) as sock:
    proc = subprocess.Popen(args,cwd=trial,stdin=subprocess.DEVNULL,stdout=log,stderr=log)
    wait_for(lambda:(trial/"control.sock").is_socket(),"private QMP socket")
    sock.settimeout(10)
    os.chdir(trial)
    sock.connect("control.sock")
    wire = sock.makefile("rwb",buffering=0)
    def receive():
        reply=json.loads(wire.readline())
        packets.append(reply)
        return reply
    def request(command,identity):
        data={"execute":command,"id":identity}
        packets.append(data)
        wire.write(json.dumps(data).encode()+b"\n")
        while True:
            response=receive()
            if response.get("id")==identity:
                assert "return" in response, response
                return
    def text():
        return serial.read_text(errors="replace") if serial.exists() else ""
    try:
        assert "QMP" in receive()
        request("qmp_capabilities","handshake")
        wait_for(lambda: re.search(r'^RESET_READY phase=activate hold=\d+ live_v2=3 fourth_unpublished=yes boot=',text(),re.M),"activation witness")
        request("system_reset","reset-held-upgrade")
        wait_for(lambda:"RECOVERY_VERIFIED=1" in text(),"recovered prefix")
        assert proc.wait(timeout=20)==0
        assert "RESTART_GUEST_EXIT=0" in text()
        boots=re.findall(r"^GUEST_BOOT id=([0-9a-f-]+)",text(),re.M)
        assert len(boots)==len(set(boots))==2
    finally:
        if proc.poll() is None:
            request("quit","close-owned-fixture")
            proc.wait(timeout=10)
        (trial/"qmp.json").write_text(json.dumps(packets,indent=2)+"\n")
print("PASS",hashlib.sha256(serial.read_bytes()).hexdigest())
