// ABOUTME: Exercises the desktop's paired-server setup against a new private native credential store.
// ABOUTME: Copies the three tested products together and stops only this fixture's children.
import '../qualification-workspace.mjs';
import { spawn, spawnSync } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { rmSync, copyFileSync, mkdirSync, mkdtempSync, realpathSync, renameSync, writeFileSync } from 'node:fs';
import { join, isAbsolute } from 'node:path';
import { fileURLToPath } from 'node:url';
import { tmpdir } from 'node:os';
import { setTimeout as delay } from 'node:timers/promises';

const inputs = process.argv.slice(2);
const windowTest = inputs[0] === '--macos-window';
if (windowTest) inputs.shift();
if ((windowTest && process.platform !== 'darwin') || inputs.length !== 3 || inputs.some(path => !isAbsolute(path)) || !['darwin','linux'].includes(process.platform)) {
  throw Error('usage: node qualify.mjs [--macos-window] ABS_ENGINE ABS_HELPER ABS_TEST');
}
process.umask(0o077);
// The Mac keychain helpers restrict access to this exact synthetic fixture prefix.
const temporary = process.platform === 'darwin' ? '/private/tmp' : process.env.EARPH_TEST_SOCKET_ROOT;
const root = mkdtempSync(join(realpathSync(temporary), 'earph-paired-case.'));
if (process.platform === 'darwin') {
  process.on('exit', () => rmSync(root, { recursive: true, force: true }));
}
const bin = mkdtempSync(join(tmpdir(), 'paired-bin-'));
for (const [i, name] of ['earph-engine','earph-credential-helper','workflow-test'].entries()) {
  copyFileSync(inputs[i], join(bin,name));
}
let env = { ...process.env, EARPH_PAIRED_SETUP_FIXTURE: root };
const children = [];
let interrupted;
for (const signal of ['SIGHUP','SIGINT','SIGTERM']) {
  process.on(signal, () => {
    interrupted = signal;
    for (const {child} of children) child.kill('SIGTERM');
  });
}
const fixturePassword = randomBytes(32);
function checked(path, args, options = {}) {
  if (interrupted) throw Error('Paired qualification interrupted by ' + interrupted);
  const result = spawnSync(path, args, {env, timeout: 60000, ...options});
  if (result.status !== 0) throw Error(`${path} failed (${result.error?.code ?? result.status})`);
  return result.stdout;
}
function service(path,args) {
  const child = spawn(path,args,{env,stdio:['pipe','ignore','ignore']});
  const done = new Promise(resolve => {
    child.once('error',resolve);
    child.once('close',resolve);
  });
  children.push({child,done});
  return child;
}
function helper(action, operation, config) {
  const body = Buffer.from(JSON.stringify({version:1,operation,config,action}));
  const header = Buffer.alloc(4);
  header.writeUInt32BE(body.length);
  const response = checked(join(bin,'earph-credential-helper'), ['credential-helper'], { input:Buffer.concat([header,body]) });
  if (response.readUInt32BE() !== response.length-4) throw Error('Invalid helper frame');
  const parsed = JSON.parse(response.subarray(4));
  if (parsed.operation !== operation || parsed.version !== 1) throw Error('Invalid helper operation');
  return parsed.result;
}
try {
  let config;
  if (windowTest) {
    const home = join(root, 'home');
    for (const dir of ['Library/Preferences', 'Library/Keychains', 'Library/Caches', 'Library/Application Support']) {
      mkdirSync(join(home, dir), {recursive:true});
    }
    mkdirSync(join(root,'rt'));
    Object.assign(env, {HOME:home, CFFIXED_USER_HOME:home, EARPH_RUNTIME:join(root,'rt')});
  }
  if (process.platform === 'darwin') {
    const input = fileURLToPath(new URL('./keychain.swift',import.meta.url));
    const search = () => checked('/usr/bin/security',['list-keychains','-d','user']);
    const before = search();
    const keychainTool = join(root,'fixture-keychain');
    checked('/usr/bin/xcrun',['swiftc',input,'-o',keychainTool]);
    checked(keychainTool,[root],{input:fixturePassword});
    if (!before.equals(search())) throw Error('The user keychain search list changed');
    config = {Keychain:{path:join(root,'earph-fixture.keychain-db')}};
  } else {
    for(const name of ['home','xdg','data','config','cache','control']) mkdirSync(join(root,name));
    const address = 'unix:path=' + join(root,'bus');
    env = {PATH:'/usr/bin:/bin', LANG:'C', HOME:join(root,'home'), XDG_RUNTIME_DIR:join(root,'xdg'),
      XDG_DATA_HOME:join(root,'data'), XDG_CONFIG_HOME:join(root,'config'), XDG_CACHE_HOME:join(root,'cache'),
      DBUS_SESSION_BUS_ADDRESS:address, EARPH_PAIRED_SETUP_FIXTURE:root};
    const conf = join(root,'dbus.conf');
    writeFileSync(conf,'<busconfig><type>session</type><listen>'+address+'</listen><auth>EXTERNAL</auth><policy context="default"><allow send_destination="*"/><allow receive_sender="*"/><allow own="*"/></policy></busconfig>');
    service('/usr/bin/dbus-daemon',['--config-file='+conf,'--nofork','--nopidfile']).stdin.end();
    const busCall = (method, argument) => spawnSync('/usr/bin/gdbus',['call','--session','--dest','org.freedesktop.DBus',
      '--object-path','/org/freedesktop/DBus','--method','org.freedesktop.DBus.'+method,...argument],{env,timeout:1500}).status===0;
    async function waitFor(test, name) {
      const deadline=Date.now()+8000;
      while (!test()) {if(Date.now()>deadline) throw Error(name+' did not start'); await delay(50);}
    }
    await waitFor(()=>busCall('ListNames',[]),'Private D-Bus');
    service('/usr/bin/gnome-keyring-daemon',['--foreground','--components=secrets','--control-directory='+join(root,'control'),'--unlock']).stdin.end(randomBytes(32).toString('hex'));
    await waitFor(()=>busCall('GetNameOwner',['org.freedesktop.secrets']),'Private Secret Service');
    config = {SecretService:{address}};
  }
  if (helper('Read',1,config).Err !== 'Missing') throw Error('Refusing to seed an existing identity');
  writeFileSync(join(root,'fixture-kind'),'paired-desktop-synthetic-v1',{flag:'wx'});
  if (windowTest) checked(join(bin,'workflow-test'),[root,'empty'],{stdio:'inherit'});
  else checked(join(bin,'workflow-test'),['--exact','first_launch_reads_an_empty_paired_catalog_without_an_error','--ignored','--nocapture'],{stdio:'inherit'});
  const bytes = () => [...randomBytes(32)];
  const selectors = windowTest ? [1] : [1,2];
  const document = {schema_version:1,static_private:bytes(),pairing_psk:bytes(),catalog:{capacity:5,records:selectors.map(i=>({
    server_public:Array(32).fill(i),psk:bytes(),last_used_order:i})),superseded_ids:[]},last_playback_server:null};
  const encoded = [...Buffer.from(JSON.stringify(document))];
  if (!Buffer.from(helper({Commit:encoded},2,config).Ok??[]).equals(Buffer.from(encoded))) throw Error('Fixture commit failed');
  const publicBytes = selectors.flatMap(i => Array(32).fill(i));
  const expected = JSON.stringify({Ok:publicBytes});
  if (JSON.stringify(helper('PairedServers',3,config)) !== expected) throw Error('Helper must return exactly the synthetic public selectors');
  if (windowTest) {
    for (const action of ['save', 'restore']) checked(join(bin,'workflow-test'),[root,action],{stdio:'inherit'});
    checked('/usr/bin/security',['lock-keychain',config.Keychain.path]);
    checked(join(bin,'workflow-test'),[root,'locked-retry'],{input:fixturePassword,stdio:['pipe','inherit','inherit']});
    checked(join(bin,'workflow-test'),[root,'change-address'],{stdio:'inherit'});
    // Give the fixture reader a distinct signature while keeping the selected Keychain and path.
    const reader = join(bin,'earph-credential-helper');
    const next = join(bin,'different-reader');
    copyFileSync(reader,next);
    checked('/usr/bin/codesign',['--force','--sign','-','--identifier','org.earph.test.keychain-reader',next]);
    checked('/usr/bin/codesign',['--verify','--strict',next]);
    renameSync(next,reader);
    checked(join(bin,'workflow-test'),[root,'access-required'],{stdio:'inherit'});
  } else {
    console.log('Native helper response contained exactly 64 public selector bytes.');
    checked(join(bin,'workflow-test'),['--exact','use_a_stored_server_from_the_local_engine_window','--ignored','--nocapture'],{stdio:'inherit'});
  }
} finally {
  for (const {child,done} of children.reverse()) {
    if (child.exitCode === null && child.signalCode === null) {
      child.kill('SIGTERM');
      const deadline=setTimeout(()=>child.kill('SIGKILL'),2000);
      await done;
      clearTimeout(deadline);
    }
  }
}
