// ABOUTME: Exercises opt-in discovery on one disposable macOS owner on loopback.
// ABOUTME: Checks actual HTTP, SSDP search, guarded shutdown and fail-closed options.
import assert from 'node:assert/strict';
import {spawn,spawnSync} from 'node:child_process';
import dgram from 'node:dgram';
import {once} from 'node:events';
import {mkdtempSync,readFileSync} from 'node:fs';
import readline from 'node:readline';
const executable=process.argv[2];
const index=String(parseInt(readFileSync(process.argv[3],'utf8').match(/lo0 index (\d+)/)[1]));
const prefix=process.argv[4];
let serial=0;
function refuse(extra) {
  const run=spawnSync(executable,['owner','--runtime',mkdtempSync(prefix+'/refusal-'),...extra],{encoding:'utf8',timeout:3000});
  assert.ok(!run.error && run.status!==0 && run.stdout.trim()==='',JSON.stringify(run));
  return run.stderr.trim();
}
const listen=['--renderer-listen','127.0.0.1:0'];
const bad=refuse([...listen,'--renderer-discovery']);
assert.match(bad,/positive --renderer-interface-index/);
assert.match(refuse([...listen,'--renderer-interface-index',index]),/requires macOS renderer discovery/);
assert.match(refuse([...listen,'--renderer-discovery','--renderer-interface-index','4294967295']),/cannot start renderer discovery/);
const runtime=mkdtempSync(prefix+'/owner-');
const processOwner=spawn(executable,['owner','--runtime',runtime,...listen,'--renderer-discovery','--renderer-interface-index',index],{stdio:['ignore','pipe','inherit']});
const lines=readline.createInterface({input:processOwner.stdout});
const search=dgram.createSocket('udp4');
function query(method,state) {
 const doc={schema_version:1,request_id:'network-query-'+ ++serial,zone_id:'main',owner_id:state?.owner_id??null,session_id:state?.session_id??null,expected_revision:state?.revision??null,payload:{method}};
 const r=spawnSync(executable,['request','--runtime',runtime],{input:JSON.stringify(doc),encoding:'utf8',timeout:4000});
 assert.equal(r.status,0,r.stderr);
 const receipt=JSON.parse(r.stdout).receipt;
 assert.equal(receipt.status,'applied');
 return receipt.result?.value;
}
try {
 const [line]=await once(lines,'line',{signal:AbortSignal.timeout(4000)});
 const owner=JSON.parse(line);
 assert.equal(owner.status,'owner');
 assert.equal(owner.renderer.discovery,true);
 assert.match(owner.renderer.address,/^127\.0\.0\.1:\d+$/);
 const location='http://'+owner.renderer.address+'/upnp/device.xml';
 const response=await fetch(location,{signal:AbortSignal.timeout(4000)});
 assert.equal(response.status,200);
 const identity=(await response.text()).match(/<UDN>(uuid:[^<]+)<\/UDN>/)[1];
 search.bind(0,'127.0.0.1');
 await once(search,'listening');
 search.setMulticastInterface('127.0.0.1');search.setMulticastTTL(0);
 const reply=once(search,'message',{signal:AbortSignal.timeout(4000)});
 search.send(Buffer.from('M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: "ssdp:discover"\r\nMX: 1\r\nST: upnp:rootdevice\r\n\r\n'),1900,'239.255.255.250');
 const [bytes,peer]=await reply;
 assert.equal(peer.address,'127.0.0.1');
 assert.equal(peer.port,1900);
 assert.ok(bytes.toString().includes(location) && bytes.toString().includes(identity));
 const state=query('state.get');
 assert.equal(state.muted,true);assert.equal(state.transport,'idle');
 const finished=once(processOwner,'exit',{signal:AbortSignal.timeout(5500)});
 query('owner.shutdown',state);
 assert.equal((await finished)[0],0);
 console.log(JSON.stringify({address:'loopback',search_reply_matches_http_identity:true,missing_and_unusable_index_refused:true,index_without_discovery_refused:true,consent:state.output_consented,muted:state.muted,owner_exit:0}));
} finally {
 search.close();lines.close();if(processOwner.exitCode===null) processOwner.kill();
}
