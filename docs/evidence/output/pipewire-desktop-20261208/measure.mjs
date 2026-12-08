// ABOUTME: Exercise two silent clients on the idle desktop's built-in analog sink.
// ABOUTME: Compare graph, kernel ownership, playback progress, settings, and process continuity.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import {createHash} from 'node:crypto';
import {spawn,spawnSync,execFileSync,execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {setTimeout as sleep} from 'node:timers/promises';
const asyncExec=promisify(execFile);
process.umask(0o077);
const work=fs.mkdtempSync(path.resolve('.scratch/physical-shared-dec7/run-'));
// Keep the short owner socket off tmpfs. Audio and receipts stay in the requested work directory.
const runtime=fs.mkdtempSync('/var/tmp/earph-shared-');
process.on('exit',()=>fs.rmSync(runtime,{recursive:true,force:true}));
const bin=fs.readFileSync('.scratch/ma-double-skip/current-directory','utf8').trim();
const ownerBin=path.join(bin,'earph-engine');
const cliBin=path.join(bin,'earph');
const cmd=(exe,args,opts={})=>execFileSync(exe,args,{encoding:'utf8',timeout:3500,maxBuffer:8e6,...opts});
const dump=()=>JSON.parse(cmd('pw-dump',[]));
const hash=bytes=>createHash('sha256').update(bytes).digest('hex');
const save=(n,d)=>fs.writeFileSync(path.join(work,n),JSON.stringify(d,null,2)+'\n');
const text=f=>fs.readFileSync(f,'utf8');
const orig=dump();
const nodes=g=>g.filter(o=>o.type==='PipeWire:Interface:Node');
const props=o=>o.info.props;
const meta=(g,n)=>g.find(o=>o.type==='PipeWire:Interface:Metadata'&&o.props['metadata.name']===n).metadata;
const def=g=>meta(g,'default').find(e=>e.key==='default.audio.sink').value.name;
const sink=nodes(orig).find(n=>props(n)['node.name']===def(orig));
const sinkName=def(orig);
assert.equal(props(sink)['alsa.driver_name'],'snd_hda_intel');
assert.equal(props(sink)['api.alsa.pcm.card'],1);
assert.equal(props(sink)['alsa.device'],0);
assert.equal(sink.info.state,'suspended');
const pcm='/proc/asound/card1/pcm0p/sub0';
assert.match(text(pcm+'/info'),/name: ALC700 Analog/);
assert.equal(text(pcm+'/status').trim(),'closed');
const settings=g=>Object.fromEntries(meta(g,'settings').filter(e=>/^clock\./.test(e.key)).map(e=>[e.key,e.value]));
const initialSettings=settings(orig);
assert.equal(Number(initialSettings['clock.rate']),48000);
assert.equal(Number(initialSettings['clock.force-rate']),0);
const sinkLevel=g=>nodes(g).find(o=>o.id===sink.id).info.params.Props.map(p=>({mute:p.mute,volume:p.volume,channelVolumes:p.channelVolumes,channelMap:p.channelMap,softMute:p.softMute,softVolumes:p.softVolumes}));
const baselineLevel=sinkLevel(orig);
const services=Object.fromEntries(['pipewire','wireplumber'].map(n=>[n,Number(cmd('systemctl',['--user','show','--property','MainPID','--value',n]).trim())]));
const birth=p=>text('/proc/'+p+'/stat').split(') ').at(-1).split(' ')[19];
const stamps=Object.fromEntries(Object.entries(services).map(([k,p])=>[k,birth(p)]));
const owned=[],pids=new Set();
let peer,owner,sequence=0,expectedForce=initialSettings['clock.force-rate'],changed=false,aborted=null,lastStart,guardCount=0;
const result={date_utc:new Date().toISOString(),source_commit:'c6176490e2e9c07be4eb9e70ac3b97d545b5b3f5',binaries:{engine_sha256:hash(fs.readFileSync(ownerBin)),cli_sha256:hash(fs.readFileSync(cliBin))},desktop:{driver:props(sink)['alsa.driver_name'],card:props(sink)['alsa.card_name'],pcm:'ALC700 Analog',factory:props(sink)['factory.name'],direct_endpoint:'hw:1,0',system_endpoint:'pipewire',server:cmd('pw-cli',['--version']).trim().split('\n').at(-1),policy:cmd('wireplumber',['--version']).trim().split('\n').at(-1)},clock_before:initialSettings,initial_pcm:'closed',observations:{}};
const ownedStart=(name,exe,args)=>{
 const fd=fs.openSync(path.join(work,name+'.log'),'wx');
 try {const p=spawn(exe,args,{stdio:['ignore',fd,fd],env:{...process.env,EARPH_RUNTIME:runtime}}); owned.push(p);pids.add(p.pid);return p;} finally {fs.closeSync(fd);}
};
const appPid=(g,n)=>Number(props(n)['application.process.id']??g.find(o=>o.id===props(n)['client.id'])?.info?.props?.['application.process.id']);
const streams=g=>nodes(g).filter(n=>props(n)['media.class']==='Stream/Output/Audio');
const check=g=>{
 if(aborted)throw aborted;
 assert.equal(def(g),sinkName,'default sink changed');
 assert.deepEqual(sinkLevel(g),baselineLevel,'sink volume changed');
 assert.deepEqual(settings(g),{...initialSettings,'clock.force-rate':expectedForce},'concurrent clock change');
 for(const s of streams(g))assert(pids.has(appPid(g,s)),'foreign playback');
 for(const [k,p] of Object.entries(services))assert.equal(birth(p),stamps[k],'service lifetime changed');
 guardCount++;
 return g;
};
check(orig);
const checkNow=()=>check(dump());
const request=(payload,state,session)=>{
 const wire={schema_version:1,request_id:'silent-'+ ++sequence,zone_id:'main',owner_id:state?.owner_id??null,session_id:session??state?.session_id??null,expected_revision:state?.revision??null,payload};
 if(payload.method==='sessions.start')lastStart=wire;
 const r=JSON.parse(cmd(ownerBin,['request','--runtime',runtime],{input:JSON.stringify(wire)+'\n'})).receipt;
 assert(['accepted','applied'].includes(r.status),r.status);
 return r.result?.value;
};
const state=()=>request({method:'state.get'});
const apply=(p,s)=>request(p,state(),s);
const select=(route,endpoint,device)=>{apply({method:'output.select',output:{backend:'alsa',route,endpoint,device_id:device,profile_id:'physical-test',period_frames:512,buffer_frames:4096,volume_mode:'software',fidelity:'compatible_conversion'}});apply({method:'output.consent',device_id:device,profile_id:'physical-test'});};
const wait=async(label,probe)=>{for(let i=0;i<75;i++){checkNow();const v=probe();if(v)return v;await sleep(65);}throw Error('timeout '+label);};
const identity=p=>{assert.equal(birth(p.pid),p.birth);assert.equal(p.exitCode,null);};
const ownerOfPCM=()=>{
 const status=text(pcm+'/status');assert.match(status,/state:\s*RUNNING/);
 const tid=Number(status.match(/owner_pid\s*:\s*(\d+)/)?.[1]);
 assert.equal(Number(text('/proc/'+tid+'/status').match(/^Tgid:\s*(\d+)/m)[1]),services.pipewire);
 return Object.fromEntries(text(pcm+'/hw_params').trim().split('\n').map(l=>l.split(': ')));
};
const peerPos=()=>{
 for(const fd of fs.readdirSync('/proc/'+peer.pid+'/fd')){
  let f;try{f=fs.readlinkSync('/proc/'+peer.pid+'/fd/'+fd);}catch{continue;}
  if(f===wav)return Number(text('/proc/'+peer.pid+'/fdinfo/'+fd).match(/^pos:\s*(\d+)/m)[1]);
 }
 throw Error('peer WAV position unavailable');
};
const graphSummary=(g,shared)=>{
 const s=nodes(g).find(n=>n.id===sink.id);
 assert.equal(s.info.state,'running'); const clients={};
 for(const [label,proc] of (shared?[['peer',peer],['earph',owner]]:[['peer',peer]])){
  const n=streams(g).find(n=>appPid(g,n)===proc.pid);
  if(!n||n.info.state!=='running')return null;
  const links=g.filter(l=>l.type==='PipeWire:Interface:Link'&&l.info['output-node-id']===n.id&&l.info['input-node-id']===sink.id&&l.info.state==='active');
  if(links.length!==2)return null;
  clients[label]={state:n.info.state,active_links_to_physical_sink:links.length,format:n.info.params.Format?.map(f=>({format:f.format,rate:f.rate,channels:f.channels}))};
 }
 return clients;
};
async function sample(rate,shared) {
 const g=await wait('active peer links',()=>{const g=checkNow();return graphSummary(g,shared)&&g;});
 const st=shared?state():null;
 const start=peerPos(),first=st?.playback?.submitted_frames;
 const top=(await asyncExec('pw-top',['-b','-n','2'],{timeout:4000})).stdout;
 const row=top.trimEnd().split('\n').filter(l=>/^R\s/.test(l)&&l.trimEnd().endsWith(sinkName)).at(-1);
 assert(row,'missing running driver');const bits=row.trim().split(/\s+/);assert.equal(Number(bits[3]),rate);
 const next=shared?state():null;
 const end=peerPos();
 assert(end>start,'peer position did not advance');
 const clients=graphSummary(checkNow(),shared);assert(clients);
 if(shared){assert.equal(st.transport,'playing');assert.equal(st.session_id,next.session_id);assert(next.playback.submitted_frames>first);}
 identity(peer);identity(owner);
 return {driver_clock_hz:Number(bits[3]),driver_quantum_frames:Number(bits[2]),driver_state:'running',clients,peer_file_byte_offsets:[start,end],...(shared?{session:next.session_id,earph_submitted_frames:[first,next.playback.submitted_frames],client_format:next.playback.backend.client_format,device_format:next.playback.backend.device_format,preservation:next.playback.backend.preservation}:{}),alsa_active:ownerOfPCM()};
}
const audio=Buffer.alloc(44+60*48000*4);
audio.write('RIFF');audio.writeUInt32LE(audio.length-8,4);audio.write('WAVEfmt ',8);audio.writeUInt32LE(16,16);audio.writeUInt16LE(1,20);audio.writeUInt16LE(2,22);audio.writeUInt32LE(48000,24);audio.writeUInt32LE(192000,28);audio.writeUInt16LE(4,32);audio.writeUInt16LE(16,34);audio.write('data',36);audio.writeUInt32LE(audio.length-44,40);
const wav=path.join(work,'silence.wav');
fs.writeFileSync(wav,audio);const verified=fs.readFileSync(wav);assert(verified.subarray(44).every(b=>b===0));result.fixture={format:'stereo 48000 Hz S16LE PCM WAV',frames:(verified.length-44)/4,nonzero_payload_bytes:0,sha256:hash(verified),both_clients_read_same_file:true};
let guard;
const terminate=()=>{for(const p of [...owned].reverse())if(p.exitCode===null&&p.signalCode===null)p.kill('SIGTERM');};
const signalAbort=()=>{aborted=Error('operator interrupt');terminate();};
for(const s of ['SIGTERM','SIGINT','SIGHUP'])process.on(s,signalAbort);
try {
 checkNow();
 owner=ownedStart('owner',ownerBin,['owner','--runtime',runtime]);owner.birth=birth(owner.pid);
 await wait('owner ready',()=>fs.existsSync(path.join(runtime,'endpoint.json')));
 result.owner_id_verified=Boolean(state().owner_id);
 const build=JSON.parse(request({method:'diagnostics.preview'}).report.bytes).running_build.record;
 assert.equal(build.commit.value,result.source_commit);
 result.build={commit:build.commit.value,source_dirty:build.source_dirty.value};
 checkNow();
 peer=ownedStart('peer','pw-play',['--target',sinkName,wav]);peer.birth=birth(peer.pid);
 guard=setInterval(()=>{if(aborted)return;try{checkNow();}catch(e){aborted=e;terminate();}},85);
 await wait('peer processing',()=>{const g=checkNow();return nodes(g).find(n=>n.id===sink.id)?.info.state==='running'&&graphSummary(g,false);});
 select('system','pipewire','built-in-shared');apply({method:'queue.append',path:wav});
 const q=request({method:'queue.get',offset:0,limit:2});assert.equal(q.entries.length,1);
 apply({method:'queue.select',id:q.entries[0].id});
 apply({method:'sessions.start',source:'local_file',device_id:'built-in-shared',takeover:false,seekable:true},'shared');
 await wait('prepared',()=>{const s=state();return s.muted&&s.playback?.backend;});
 apply({method:'mute.set',muted:false});await wait('playing',()=>state().transport==='playing');
 result.observations.shared_48000=await sample(48000,true);save('partial.json',result);
 checkNow();changed=true;cmd('pw-metadata',['-n','settings','0','clock.force-rate','44100']);
 expectedForce=44100;
 if(typeof initialSettings['clock.force-rate']==='string')expectedForce='44100';
 checkNow();
 result.observations.shared_44100=await sample(44100,true);save('partial.json',result);
 const signal=request({method:'signal_path.get'}).report;
 assert.equal(signal.observed.backend.preservation,'unverified');assert(signal.unknown_segments.includes('output_route_internals'));
 result.signal_path={backend_client_format:signal.observed.backend.client_format,backend_device_format:signal.observed.backend.device_format,preservation:signal.observed.backend.preservation,unknown_segments:signal.unknown_segments};
 apply({method:'sessions.stop'});await wait('stopped',()=>state().transport==='idle');
 select('direct_hardware','hw:1,0','built-in-direct');
 checkNow(); assert(graphSummary(checkNow(),false));ownerOfPCM();
 apply({method:'sessions.start',source:'local_file',device_id:'built-in-direct',takeover:false,seekable:true},'direct');
 const s=await wait('refusal',()=>{const s=state();return s.transport==='failed'&&s;});
 assert.equal(s.error,'DEVICE_UNAVAILABLE');assert(s.muted);ownerOfPCM();
 const received=spawnSync(ownerBin,['request','--runtime',runtime],{input:JSON.stringify(lastStart),encoding:'utf8',timeout:3500});
 assert.equal(received.status,1);const receipt=JSON.parse(received.stdout).receipt;
 assert.equal(receipt.request_id,lastStart.request_id);assert.equal(receipt.status,'failed');
 const fault=text(path.join(work,'owner.log')).split('\n').filter(l=>l.startsWith('{"backend_fault":')).map(l=>JSON.parse(l).backend_fault).find(f=>f.native_errno===16);
 assert.equal(fault.message,receipt.error.message);assert.equal(fault.code,s.error);
 const cli=cmd(cliBin,['--runtime',runtime,'status']).split('\n').filter(l=>/^(output|state|error)\s/.test(l));assert(cli.some(l=>l.includes('DEVICE_UNAVAILABLE')));
 result.direct={same_pcm_held_by_original_pipewire_before_and_after:true,state:s.transport,muted:s.muted,errno:fault.native_errno,error:receipt.error,cli_status:cli};
 result.observations.peer_after_direct_refusal=await sample(44100,false);
 checkNow();identity(owner);identity(peer);
 result.continuity={original_pipewire_and_wireplumber_proc_start_times_unchanged:true,original_earph_and_peer_proc_start_times_unchanged:true};
 apply({method:'owner.shutdown'});await wait('owner exit',()=>owner.exitCode===0);
 result.owner_exit=owner.exitCode;result.outcome='pass';
} catch(e){result.outcome='incomplete';result.failure=e.message;console.error(e.stack);}
finally {
 clearInterval(guard);terminate();
 for(let i=0;i<80&&owned.some(p=>p.exitCode===null&&p.signalCode===null);i++)await sleep(25);
 for(const child of owned)if(child.exitCode===null&&child.signalCode===null){
  const exited=new Promise(resolve=>child.once('close',resolve));
  child.kill('SIGKILL');await exited;
 }
 if(changed){
  const now=settings(dump())['clock.force-rate'];
  if(Number(now)===44100)cmd('pw-metadata',['-n','settings','0','clock.force-rate',String(initialSettings['clock.force-rate'])]);
  else if(String(now)!==String(initialSettings['clock.force-rate']))result.restore_conflict=true;
 }
 const final=dump();result.clock_restored=settings(final);
 result.cleanup={owned_processes_gone:owned.every(p=>p.exitCode!==null||p.signalCode!==null),sink_volume_mute_and_default_equal:JSON.stringify(sinkLevel(final))===JSON.stringify(baselineLevel)&&def(final)===sinkName,desktop_service_process_lifetimes_unchanged:Object.entries(services).every(([k,p])=>birth(p)===stamps[k]),playback_streams_remaining:streams(final).length,guard_samples:guardCount};
 save('result.json',result); console.log(path.relative(process.cwd(),work),result.outcome,JSON.stringify(result.cleanup),JSON.stringify(result.clock_restored));
 if(result.outcome!=='pass'||result.restore_conflict||JSON.stringify(initialSettings)!==JSON.stringify(result.clock_restored)||!result.cleanup.sink_volume_mute_and_default_equal||!result.cleanup.owned_processes_gone)process.exitCode=1;
}
