# ABOUTME: Observes a prepared DFF and a later PCM append through a standalone Linux owner.
# ABOUTME: Uses per-run ALSA file/null configurations and reports terminal receipts without playback.
require 'open3'
require 'tmpdir'
require 'timeout'
require 'json'
require 'digest'

unless system(File.expand_path('../../../../scripts/active_test_workspace.py', __dir__))
  exec File.expand_path('../../../../scripts/test-workspace', __dir__), '--', RbConfig.ruby, __FILE__, *ARGV
end

def check(condition, message)
  raise message unless condition
end

def chunk(id, bytes)
  id + [bytes.bytesize].pack('Q>') + bytes + ("\0" * (bytes.bytesize % 2))
end

def observe(engine, policy)
  Dir.mktmpdir('ac11-') do |root|
    dff = File.join(root, 'owned.dff')
    wave = File.join(root, 'owned.wav')
    pcm = [1, -1].pack('s<*') * 256
    wave_bytes = 'WAVEfmt ' + [16, 1, 2, 48_000, 192_000, 4, 16].pack('VvvVVvv') + 'data' + [pcm.size].pack('V') + pcm
    File.binwrite(wave, 'RIFF' + [wave_bytes.size].pack('V') + wave_bytes)
    props = 'SND ' + chunk('FS  ', [2_822_400].pack('N')) + chunk('CHNL', [2].pack('n') + 'SLFTSRGT') + chunk('CMPR', "DSD \x03raw")
    File.binwrite(dff, chunk('FRM8', 'DSD ' + chunk('FVER', [1,5,0,0].pack('C*')) + chunk('PROP', props) + chunk('DSD ', [18, 52].pack('CC') * 4096)))
    capture = File.join(root, 'never-opened.raw')
    endpoint = 'ac11_' + File.basename(root).tr('-', '_')
    conf = File.join(root, 'alsa.conf')
    File.write(conf, %(pcm.null {type null}\npcm.#{endpoint} {type file slave.pcm null file "#{capture}" format raw}\n))
    env = {'HOME'=>root, 'XDG_CONFIG_HOME'=>root, 'XDG_DATA_HOME'=>root, 'ALSA_CONFIG_PATH'=>conf}
    runtime = Dir.mktmpdir('r', ENV.fetch('EARPH_TEST_SOCKET_ROOT'))
    input, output, errors, process = Open3.popen3(env, engine, 'owner', '--runtime', runtime)
    input.close
    begin
      check(JSON.parse(Timeout.timeout(5) {output.readline}).fetch('status') == 'owner', 'owner startup')
      sequence = 0
      request = lambda do |payload, basis = nil, session = nil|
        sequence += 1
        envelope = {schema_version:1, request_id:"ac11-#{sequence}", zone_id:'main', payload:payload}
        if basis
          envelope.merge!(owner_id:basis.fetch('owner_id'), expected_revision:basis.fetch('revision'), session_id:session || basis['session_id'])
        end
        bytes, stderr, _status = Open3.capture3(env, engine, 'request', '--runtime', runtime, stdin_data:JSON.generate(envelope))
        raise stderr if bytes.empty?
        JSON.parse(bytes).fetch('receipt')
      end
      read = ->(payload) {request.call(payload).fetch('result').fetch('value')}
      state = -> {read.call(method:'state.get')}
      change = lambda do |payload, wanted='applied', session=nil|
        reply = request.call(payload, state.call, session)
        check(reply.fetch('status') == wanted, reply)
        reply
      end
      wait = lambda do |&predicate|
        Timeout.timeout(7) do
          loop do
            snapshot = state.call
            break snapshot if predicate.call(snapshot)
            sleep 0.015
          end
        end
      end
      context = {device_id:'ac11',profile_id:'fixed'}
      change.call({method:'output.select',output:context.merge(backend:'alsa',route:'system',endpoint:endpoint,period_frames:64,buffer_frames:256,volume_mode:'fixed',fidelity:policy)})
      change.call({method:'volume.set',millidecibels:0,ramp_frames:0})
      change.call(context.merge(method:'output.consent'))
      change.call(context.merge(method:'volume.arm_fixed'))
      change.call({method:'queue.append',path:dff})
      change.call({method:'sessions.start',source:'local_file',device_id:'ac11',takeover:false,seekable:true}, 'accepted', 'ac11-run')
      before = wait.call { |s| s['dsd_playback'] && s['transport'] == 'buffering' }
      dsd_state = before.fetch('dsd_playback')
      check(before['muted'] && before['output_consented'] && dsd_state['source_position_bits'] == 0 && dsd_state['output'].nil?, 'prepared DSD state')
      denied = change.call({method:'mute.set',muted:false}, 'rejected')
      check(denied.dig('error','code') == 'SAFETY_POLICY_BLOCKED', denied)
      append = change.call({method:'queue.append',path:wave})
      terminal = wait.call { |s| s['transport'] == 'failed' }
      entries = read.call(method:'queue.get',offset:0,limit:2).fetch('entries')
      check(entries.map { |entry| entry['path'] } == [dff,wave], 'queue order')
      check(entries[0].dig('status','state') == 'dsd_ready' && entries[1]['status'] == {'code'=>'FORMAT_UNSUPPORTED','state'=>'failed'}, entries)
      check(terminal['muted'] && terminal['output_consented'] == false && terminal['error'] == 'FORMAT_UNSUPPORTED', terminal.slice('muted','error','output_consented'))
      check(!File.exist?(capture), 'capture file appeared')
      shutdown = request.call({method:'owner.shutdown'}, terminal)
      check(%w[accepted applied].include?(shutdown.fetch('status')), shutdown)
      check(process.join(5) && process.value.success?, 'owner did not exit')
      {policy:policy, dff_sha256:Digest::SHA256.file(dff).hexdigest, wav_sha256:Digest::SHA256.file(wave).hexdigest, prepared_transport:before['transport'], prepared:dsd_state.slice('source_format','source_entry_id','source_position_bits','total_source_bits','qualification','output','completion_basis'), unmute:denied.slice('status','error'), append:append.slice('status','revision'), terminal:terminal.slice('transport','muted','error','output_consented','epochs'), queue:entries.map { |e| e.slice('id','status') }, capture_created:File.exist?(capture), owner_exit:process.value.exitstatus}
    ensure
      if process.alive?
        Process.kill('TERM',process.pid)
        process.join(5)
      end
      output.close
      errors.close
    end
  end
end

engine = File.realpath(ARGV.fetch(0))
puts JSON.pretty_generate({engine_sha256:Digest::SHA256.file(engine).hexdigest, runs:%w[strict_preservation compatible_conversion].map { |policy| observe(engine,policy) }})
