# ABOUTME: Observes only a packaged app and the child engine in its isolated private runtime.
# ABOUTME: Confirms a safe initial state, then shuts the owner down through its verified packaged CLI.
import ctypes,json,os,plistlib,subprocess,sys,time
from pathlib import Path
root=Path.cwd()
app=root/'candidate-startup/Earph.app'
exe=app/'Contents/MacOS'
plist=plistlib.loads((app/'Contents/Info.plist').read_bytes())
assert plist['CFBundleExecutable']=='earph-desktop'
home=root/'home2'
assert sys.argv[1:] in ([], ['--explicit-runtime'])
explicit = bool(sys.argv[1:])
default = home/'.earph'
runtime = home/'selected' if explicit else default
assert not default.exists() and not runtime.exists()
env={**os.environ,'HOME':str(home),'CFFIXED_USER_HOME':str(home)}
env.pop('EARPH_RUNTIME', None)
if explicit:
    env['EARPH_RUNTIME'] = str(runtime)
def run(args):
    return subprocess.run(args,check=True,capture_output=True,env=env,timeout=8)
def cli(*args):
    if explicit:
        return run([exe/'earph', *args])
    return run([exe/'earph','--runtime',runtime,*args])
assert run([root/'probe',home]).stdout.strip()==b'private home matched'
report=json.loads((root/'product-proof.json').read_bytes())
report['source_commit'] = report.pop('source')
with (root/'gui2.log').open('xb') as log:
    gui=subprocess.Popen([exe/plist['CFBundleExecutable']],stdin=subprocess.DEVNULL,stdout=log,stderr=log,env=env)
    approved=None
    try:
        deadline=time.monotonic()+18
        while time.monotonic()<deadline:
            assert gui.poll() is None, 'packaged GUI exited before its owner connected'
            logs=list(home.glob('gui-*/owner.stdout.log'))
            if len(logs)==1 and logs[0].stat().st_size:
                announcement=json.loads(logs[0].read_bytes().splitlines()[0])
                if announcement.get('status')=='owner':
                    approved=announcement['owner_id']
                    break
            time.sleep(.1)
        assert approved, 'no owner announcement under private Foundation home'
        status=json.loads(cli('status','--json').stdout)
        assert status['owner_id']==approved and status['transport']=='idle' and status['muted'] and not status['output_consented']
        assert all(status[k] is None for k in ['source','session_id','output','output_id','playback','error'])
        matches=[]
        for pid in run(['/usr/bin/pgrep','-P',str(gui.pid)]).stdout.decode().splitlines():
            assert pid.isdigit()
            path=ctypes.create_string_buffer(4096)
            lib=ctypes.CDLL('/usr/lib/libproc.dylib')
            result=lib.proc_pidpath(int(pid),path,ctypes.sizeof(path))
            assert result>0, 'cannot read path for own child'
            if Path(os.fsdecode(path.value)).samefile(exe/'earph-engine'):
                assert int(pid) in [int(n) for n in run(['/usr/sbin/lsof','-a','-p',pid,'-t',runtime/'owner.lock']).stdout.splitlines()]
                matches.append(int(pid))
        assert len(matches)==1, 'no unique packaged engine child with the private runtime'
        assert not explicit or not default.exists()
        reply=cli('quit')
        (root/'quit.txt').write_bytes(reply.stdout)
        deadline=time.monotonic()+6
        while time.monotonic()<deadline:
            probe=subprocess.run(['/bin/ps','-p',str(matches[0]),'-o','command='],capture_output=True)
            if probe.returncode==1: break
            time.sleep(.1)
        else: raise RuntimeError('private owner still present after CLI Quit')
        approved=None
        report.update(runtime_choice='environment' if explicit else 'app_default',foundation_private_home=True,private_mode=oct(runtime.stat().st_mode & 0o777),matching_owner_log_and_cli=True,
                      matching_packaged_engine_children=len(matches),transport=status['transport'],muted=status['muted'],revision=status['revision'],
                      output=status['output'],consent=status['output_consented'],source=status['source'],quit_exit=reply.returncode,
                      owner_reaped=True,gui_alive_until_owner_quit=gui.poll() is None)
    finally:
        if approved:
            for address in {runtime, default}:
                if not address.exists():
                    continue
                command = [exe/'earph', '--runtime', address]
                r = subprocess.run([*command, 'status', '--json'], capture_output=True, env=env, timeout=5)
                if r.returncode == 0 and json.loads(r.stdout)['owner_id'] == approved:
                    run([*command, 'quit'])
        if gui.poll() is None:
            gui.terminate()
            gui.wait(timeout=10)
report['gui_teardown_exit']=gui.returncode
(root/'observation.json').write_text(json.dumps(report,indent=2)+'\n')
