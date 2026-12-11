# ABOUTME: Check Music Assistant's two process lifetimes against Earph's receiver observations.
# ABOUTME: Decode both complete captures and measure a half second of stereo output in each.
require "digest"
require "json"
require "open3"

def check(condition, name)
  abort "Verification failed for #{name}" unless condition
end

def decode(file)
  metadata, error, result = Open3.capture3("ffprobe", "-v", "error", "-select_streams", "a:0",
    "-show_entries", "stream=codec_name,sample_rate,channels,bits_per_raw_sample", "-of", "json", file)
  abort "Could not inspect #{file}: #{error}" unless result.success?
  stream = JSON.parse(metadata).fetch("streams").fetch(0)
  check(stream.values_at("codec_name","sample_rate","channels","bits_per_raw_sample") == ["flac","48000",2,"16"], "#{file} format")
  raw, error, result = Open3.capture3("ffmpeg", "-nostdin", "-v", "error", "-threads", "1", "-i", file,
                                      "-map", "0:a:0", "-c:a", "pcm_s16le", "-f", "s16le", "pipe:1", binmode: true)
  abort "Could not decode #{file}: #{error}" unless result.success?
  raw
end

# Fit a sine and cosine to each quarter second. Check the weaker channel in both windows.
def tone_fraction(raw, first, hz)
  points = (0...12_000).step(8).to_a
  phase = points.map { |n| 2*Math::PI*hz*n/48_000 }
  waves = [phase.map { |x| Math.sin(x) }, phase.map { |x| Math.cos(x) }]
  [0, 12_000].product([0, 1]).map do |offset, channel|
    values = raw.byteslice((first+offset)*4, 48_000).unpack("s<*")
    signal = points.map { |i| values[2*i+channel] }
    energy = signal.sum { |v| v*v }
    return 0.0 if energy < 10_000*signal.length
    2*waves.sum { |wave| wave.zip(signal).sum { |a,b| a*b }**2 } / (energy*signal.size)
  end.min
end

Dir.chdir(__dir__)
record = JSON.parse(File.read("restart.json"))
events = record.fetch("server_events")
names = %w[server queue shutdown-complete server queue requested queue]
check(events.map { |e| e.fetch("name") } == names, "server event order")
first, before, shutdown, second, idle, action, after = events
check([first, second].all? { |e| e.values_at("version","aiosendspin") == ["2.10.12","10.2.1"] }, "server versions")
check(first["pid"] != second["pid"] && shutdown["pid"] == first["pid"], "server restart")
check(events.take(3).all? { |e| e.values_at("generation","pid") == [1,first["pid"]] }, "first process")
check(events.drop(3).all? { |e| e.values_at("generation","pid") == [2,second["pid"]] }, "replacement process")
queue_fields = %w[stage paired connected items index state title]
check(before.values_at(*queue_fields) == ["before-shutdown",true,true,2,0,"playing","Moss Circuit"], "original queue")
check(idle.values_at(*queue_fields) == ["reconnected",true,true,0,nil,"idle",nil], "empty queue on reconnect")
check(action["action"] == "play_media", "explicit server playback request")
check(after.values_at(*queue_fields) == ["after-resume",true,true,1,0,"playing","Violet Arc"], "replacement queue")

columns = record.fetch("receiver_columns")
rows = record.fetch("receiver_samples").map do |row|
  check(row.size == columns.uniq.size, "receiver field count")
  columns.zip(row).to_h
end
check(rows.size == 67 && rows.each_cons(2).all? { |a,b| a.fetch("ms") < b.fetch("ms") }, "sample count and order")
check(rows.all? { |r| r.fetch("owner") == 1 && r.fetch("error").nil? }, "owner continuity")
check(rows[0...-1].all? { |r| r.values_at("session","epochs","source","muted") == [1,[1,0],"sendspin",false] }, "session continuity")
stages = rows.to_h { |r| [r.fetch("stage"),r] }
blank = %w[title artist position_ms cover_id]
retrying = rows.select { |r| r["phase"] == "reconnecting" }
check(retrying.all? { |r| r["transport"] == "buffering" && r.values_at(*blank).all?(&:nil?) }, "outage metadata")
check(retrying.map { |r| r["last_end"] }.uniq == %w[peer_closed connect_failed deadline], "connection outcomes")
%w[process-exited while-offline before-server-command].each do |stage|
  row = stages.fetch(stage)
  check(row.values_at("phase","reconnects","submitted_frames") == ["reconnecting",0,0] && row["reconnect_attempts"] > 0, stage)
end

[%w[before 303], %w[after 506]].each do |stage, frequency|
  row = stages.fetch(stage)
  title, artist, count = stage == "before" ? ["Moss Circuit","Grove Quartet",0] : ["Violet Arc","Wren Duo",1]
  check(row.values_at("title","artist","phase","transport","reconnects") == [title,artist,"streaming","playing",count], "#{stage} stream")
  check(row["position_ms"] >= 2200 && row["submitted_frames"] > 0 && row["cover_id"], "#{stage} metadata")
  cap = record.fetch("captures").fetch(stage)
  raw = decode("#{stage}.flac")
  check(raw.bytesize == cap.fetch("frames")*4 && Digest::SHA256.hexdigest(raw) == cap.fetch("sha256"), "#{stage} complete PCM")
  hz = Integer(frequency)
  start = cap.fetch("first_frame")
  check(cap["hz"] == hz && start >= 0 && start+24_000 == cap["end_frame"] && cap["end_frame"] <= cap["frames"], "#{stage} bounds")
  fractions = [303,506,777].to_h { |candidate| [candidate,tone_fraction(raw,start,candidate)] }
  wanted = fractions.delete(hz)
  check(wanted > 0.93 && fractions.values.max < 0.05, "#{stage} stereo tone")
  check((wanted-cap.fetch("minimum_channel_fraction")).abs < 0.000006, "#{stage} recorded tone fraction")
end
check(stages["before"]["cover_id"] != stages["after"]["cover_id"], "changed artwork ID")
stop = rows.last
check(stop.values_at("stage","transport","phase","session",*blank) == ["stopped","idle","closed",nil,nil,nil,nil,nil], "stop")
puts "Verified two Music Assistant processes, an empty restored queue, one Earph session, and 303 Hz then 506 Hz in stereo."
