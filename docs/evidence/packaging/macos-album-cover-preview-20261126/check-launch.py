# ABOUTME: Starts the extracted one-click preview and validates its matching private child.
# ABOUTME: Asks only this application's verified PID and executable to quit normally.
import ctypes, json, os, subprocess, sys, time
from pathlib import Path
s=Path(sys.argv[1]).resolve()
root=s/'unpacked'/'Earph Preview'
app=root/'Earph'/'Earph.app'
binary=app/'Contents/MacOS'
lib=ctypes.CDLL('/usr/lib/libproc.dylib')
def exe(pid):
    b=ctypes.create_string_buffer(4096)
    return Path(os.fsdecode(b.value)) if lib.proc_pidpath(pid,b,len(b))>0 else None
def run(*args,env=None):
    return subprocess.run(args,env=env,capture_output=True,timeout=8)
with (s/'launch.log').open('x') as log:
    gui=subprocess.Popen([root/'Try Earph.command'],stdout=subprocess.PIPE,stderr=log,text=True)
    preview=Path(gui.stdout.readline().strip().removeprefix('Earph preview folder: '))
    assert preview.parent==Path('/private/tmp') and preview.name.startswith('earph-preview.') and preview.stat().st_mode & 0o777==0o700
    runtime=preview/'owner'
    env={**os.environ,'HOME':str(preview/'home'),'CFFIXED_USER_HOME':str(preview/'home'),'EARPH_RUNTIME':str(runtime)}
    assert run(s/'check-home',preview/'home',env=env).stdout.strip()==b'private home matched'
    owner=None
    try:
        for _ in range(160):
            assert gui.poll() is None
            child=run('/usr/bin/pgrep','-P',str(gui.pid))
            matches=[int(p) for p in child.stdout.split() if exe(int(p))==binary/'earph-engine']
            assert len(matches)<=1
            if matches and (runtime/'owner.lock').is_file():
                r=run(binary/'earph','status','--json',env=env)
                if r.returncode==0:
                    state=json.loads(r.stdout)
                    if state.get('owner_id'):
                        owner=matches[0]
                        break
            time.sleep(.1)
        assert owner and exe(gui.pid)==binary/'earph-desktop'
        lock=run('/usr/sbin/lsof','-a','-p',str(owner),'-t',runtime/'owner.lock')
        assert lock.returncode==0 and str(owner).encode() in lock.stdout.splitlines()
        assert state['transport']=='idle' and state['muted'] and state['output'] is None and not state['output_consented']
        assert not (preview/'home'/'.earph').exists()
    finally:
        if gui.poll() is None:
            assert exe(gui.pid)==binary/'earph-desktop'
            result=run(s/'quit-window',str(gui.pid),app)
            assert result.returncode==0,(result.returncode,result.stderr)
            assert gui.wait(timeout=15)==0
    assert owner and exe(owner) is None
    (s/'startup.json').write_text(json.dumps({'extracted_launcher':True,'owner_executable_matched':True,'runtime_lock_matched':True,'private_foundation_home':True,'private_default_runtime_created':False,'transport':state['transport'],'muted':state['muted'],'output':state['output'],'consent':state['output_consented'],'app_exit':gui.returncode,'owner_reaped':True},indent=2)+'\n')
