# ABOUTME: Starts the packaged Linux window on an empty or already occupied private runtime.
# ABOUTME: Checks native queue labels, idle owner identity and clean Quit without user setup.
import hashlib
import json
import os
from pathlib import Path
import subprocess

import observe

BIN = Path('/binset/bin')
OUT = Path('/results')
observe.XDO = '/usr/bin/xdotool'
observe.ENGINE = str(BIN / 'earph-engine')

def engine_pids():
    result = []
    for exe in Path('/proc').glob('[0-9]*/exe'):
        try:
            if exe.readlink() == BIN / 'earph-engine':
                result.append(int(exe.parent.name))
        except (FileNotFoundError, PermissionError):
            pass
    return sorted(result)

def state(env):
    read = subprocess.run([BIN/'earph','status','--json'], env=env, capture_output=True, timeout=4)
    if read.returncode == 3:
        return None
    read.check_returncode()
    reply = json.loads(read.stdout)
    assert reply['transport']=='idle' and reply['muted'] and not reply['output_consented']
    assert all(reply[k] is None for k in ['session_id','source','output','output_id','playback','error'])
    return reply

def trial(label, existing):
    env = os.environ.copy()
    if existing:
        env['EARPH_RUNTIME']='/tmp/owner'
    else:
        env.pop('EARPH_RUNTIME',None)
    expected = Path(env.get('EARPH_RUNTIME',str(Path(env['HOME'])/'.earph-cli')))
    assert not engine_pids()
    with (OUT/(label+'.log')).open('w') as log:
        owner = subprocess.Popen([BIN/'earph-engine','owner','--runtime', expected], env=env, stdout=log,stderr=log) if existing else None
        gui = None
        try:
            initial = observe.wait_for(lambda:state(env)) if owner else None
            gui = subprocess.Popen([BIN/'earph-desktop'],env=env,stdout=log,stderr=log)
            observe.wait_for(lambda:observe.widget('Connected: last observed owner state'))
            visible_state = state(env)
            assert visible_state is not None
            if initial:
                assert (visible_state['owner_id'],visible_state['revision'])==(initial['owner_id'],initial['revision'])
            revision = "Owner: {} · Session: none · Zone: main · Revision: {}".format(visible_state['owner_id'],visible_state['revision'])
            observe.wait_for(lambda:observe.widget(revision))
            observe.wait_for(lambda:observe.widget('0 entries. Selected: none'))
            pids=engine_pids()
            assert len(pids)==1 and (not owner or pids == [owner.pid])
            assert expected.is_dir() and expected.stat().st_mode & 0o777 == 0o700
            before=hashlib.sha256(Path('/tmp/fb/Xvfb_screen0').read_bytes()).hexdigest()
            quit_button=observe.wait_for(lambda:observe.widget('Quit','push button'))
            bounds=quit_button.get_component_iface().get_extents(observe.Atspi.CoordType.SCREEN)
            assert bounds.width>0 and bounds.height>0
            observe.run(observe.XDO,'mousemove',str(bounds.x+bounds.width//2),str(bounds.y+bounds.height//2),'click','1')
            assert gui.wait(timeout=13)==0
            if owner:
                assert owner.wait(timeout=5)==0
            observe.wait_for(lambda:not engine_pids())
            return dict(runtime=str(expected),initial_owner=bool(initial),one_owner=True,owner_matches_display=True,
                        revision=visible_state['revision'],transport=visible_state['transport'],muted=visible_state['muted'],
                        consent=visible_state['output_consented'],queue_entries=0,output=visible_state['output'],
                        frame_sha256=before,window_exit=gui.returncode,owners_after_quit=0)
        finally:
            for child in (gui,owner):
                if child and child.poll() is None:
                    child.terminate()
                    child.wait(timeout=5)

bus=observe.Gio.bus_get_sync(observe.Gio.BusType.SESSION,None)
bus.call_sync("org.a11y.Bus","/org/a11y/bus","org.freedesktop.DBus.Properties",
              "Set",observe.GLib.Variant("(ssv)",("org.a11y.Status","IsEnabled",observe.GLib.Variant("b",True))),
              None,observe.Gio.DBusCallFlags.NONE,5000,None)
result={}
for label,existing in [('default',False),('existing',True)]:
    result[label]=trial(label,existing)
    (OUT/'startup.json').write_text(json.dumps(result,indent=2)+'\n')
print(json.dumps(result))
