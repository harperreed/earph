# ABOUTME: Drives real controls and hands a temporary code to the synthetic server through a FIFO.
# ABOUTME: Retains only allowed stage names and never logs accessible text, screenshots or UI output.
import os, re, subprocess, time
from pathlib import Path
import observe
import playback_ui as ui
from gi.repository import Atspi, Gio, GLib

# Replacing an engine can retire accessibility objects halfway through a read.
# Bound the read retry and issue each mutating click once.
wait_for=observe.wait_for
def wait_for_observation(probe, timeout=16):
    def read():
        try:
            return probe()
        except GLib.Error:
            return None
    return wait_for(read, timeout)
observe.wait_for=wait_for_observation

results = Path('/results')
def stage(name):
    (results / ('ui-'+name)).touch()
def gate(name):
    observe.wait_for(lambda: (results / ('allow-'+name)).exists(), 90)
def enabled(name):
    item=ui.search(name,'push button')
    return item if item and item.get_state_set().contains(Atspi.StateType.ENABLED) else None
def code():
    try:
        for node in observe.walk(Atspi.get_desktop(0)):
            text = observe.label(node)
            if re.fullmatch('[0-9]{3}-[0-9]{3}', text):
                return text
    except GLib.Error:
        pass
    return None

def click(name, role=None):
    def available():
        item=ui.search(name,role)
        return item if item and item.get_state_set().contains(Atspi.StateType.ENABLED) else None
    node=observe.wait_for(available)
    box=node.get_component_iface().get_extents(Atspi.CoordType.SCREEN)
    assert box.width>0 and box.height>0 and box.x>=0 and box.y>=0
    observe.run(observe.XDO, "mousemove",str(box.x+min(10,box.width//2)),str(box.y+box.height//2),"click","1")
ui.click=click

def check():
    ui.target("Connect")
    wid = observe.run(observe.XDO, "search", "--name", "^Earph$").stdout.splitlines()[-1]
    observe.run(observe.XDO, "windowsize",wid,"1280","1920")
    observe.run(observe.XDO, "windowfocus","--sync",wid)
    ui.click('Connect')
    ui.click('Music Assistant')
    ui.fill('Server address (ws://IP:PORT/PATH)', os.environ['MA_ENDPOINT'])
    assert code() is None
    stage('idle')
    for case in ('cancel','pair'):
        gate(case)
        ui.click('Pair with Music Assistant')
        value = observe.wait_for(code, 35)
        stage(case+'-code-visible')
        if case == 'cancel':
            ui.click('Cancel pairing')
            del value
            ui.target('Pair with Music Assistant')
        else:
            with (results/'transfer').open('w') as pipe:
                pipe.write(value.replace('-', '')+'\n')
            del value
            ui.target('Music Assistant is paired. Start the Engine with this server.')
        assert code() is None
        stage(case+'-cleared')
    ui.click('Stop this idle Engine for setup')
    ui.click('Start Engine with paired server')
    ui.target('The Engine is configured. Choose an output and use Join configured Sendspin server to connect.')
    stage('configured')
    gate('output')
    ui.click('Output / Safety')
    ui.click('ALSA', 'toggle button')
    for field, setting in (
        ('Endpoint','gui_sink'),('Configured device ID','private-file'),('Configured profile ID','local'),
        ('Period frames','256'),('Buffer frames','1024'),
    ):
        ui.fill(field,setting)
    ui.click('Select output')
    stage('output-selected')
    gate('approve')
    ui.click('Approve current output')
    stage('output-approved')
    gate('join')
    join='Join configured Sendspin server'
    import profile_switch as profile
    profile.connect_accessibility(child.pid)
    profile.press(join)
    stage('join-pressed')
    gate('finish')
bus=Gio.bus_get_sync(Gio.BusType.SESSION,None)
bus.call_sync("org.a11y.Bus","/org/a11y/bus","org.freedesktop.DBus.Properties","Set",GLib.Variant("(ssv)",("org.a11y.Status","IsEnabled",GLib.Variant("b",True))),None,Gio.DBusCallFlags.NONE,5000,None)
child=subprocess.Popen(['/product/earph-desktop'], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
try:
    check()
except Exception as error:
    # Exception messages can include accessible text; retain only frame names.
    import traceback
    (results/'gui-error').write_text(type(error).__name__+' '+','.join(f.name+':'+str(f.lineno) for f in traceback.extract_tb(error.__traceback__)))
    raise SystemExit(1)
finally:
    if child.poll() is None:
        child.terminate()
        try: child.wait(3)
        except subprocess.TimeoutExpired: child.kill(); child.wait(3)
