# ABOUTME: Verify rapid receiver controls, ordered server queue changes and disjoint stereo observations.
# ABOUTME: Scan the full lossless output and compare the burst artwork with the parent capture.
require "digest"
require "json"
require "open3"

Dir.chdir(__dir__)
r = JSON.parse(File.read("bursts.json"))
def check(condition, label)
  raise "Verification failed for #{label}" unless condition
end
def decode(file, *args)
  data, error, status = Open3.capture3("ffmpeg", "-v", "error", "-nostdin", "-threads", "1", "-i", file,
                                       "-threads", "1", *args, "pipe:1", binmode: true)
  raise error unless status.success?
  data
end

# Use Goertzel power on every eighth stereo frame in one quarter-second observation.
def scores(samples, first, coefficients)
  channels = [0, 1].map { |c| (0...12_000).step(8).map { |i| samples.fetch(2*(first+i)+c) } }
  coefficients.to_h do |hz, coef|
    power = channels.map do |values|
      energy = values.sum { |v| v*v }
      next 0.0 if energy < 10_000*values.size
      a = b = 0.0
      values.each { |v| a, b = v + coef*a - b, a }
      2*(a*a+b*b-coef*a*b)/(values.size*energy)
    end.min
    [hz, power]
  end
end
tracks = r.fetch("tracks")
check(tracks.map { |t| t["source_rate_hz"] } == [44_100, 48_000, 96_000], "library rates")
format = {"codec"=>"pcm", "sample_rate"=>48_000, "channels"=>2, "bit_depth"=>16}
check(r["wire_formats"] == [format], "wire format")
tracks.each do |t|
  parent = "../art/#{t.fetch('parent_art_prefix')}"
  ["wire", "received"].each do |kind|
    file = "#{parent}-#{kind}.png"
    check(Digest::SHA256.file(file).hexdigest == t.fetch("#{kind}_png_sha256"), "#{file} bytes")
    pixels = decode(file, "-pix_fmt", "rgb24", "-f", "rawvideo")
    check(pixels.size == 256*256*3 && Digest::SHA256.hexdigest(pixels) == t.fetch("rgb_sha256"), "#{file} RGB")
  end
end

index = 0
bursts = r.fetch("bursts")
check(r["control_method"] == "sources.sendspin.command next", "receiver contract")
check(bursts.map { |b| b["controls"].size } == [2, 2, 4, 2], "burst sizes")
bursts.each do |b|
  old_title = tracks[index % 3]["title"]
  previous_receipt = previous_server_finish = -1
  b.fetch("controls").each do |c|
    check(c["request_ms"] > previous_receipt && c["receipt_ms"] >= c["request_ms"], "receipt chronology")
    check(c["server_start_ms"] >= c["request_ms"] && c["server_start_ms"] > previous_server_finish &&
          c["server_finish_ms"] >= c["server_start_ms"], "server chronology")
    check(c["queue_before"] == index && c["ordinal"] == index+1 && c["queue_after"] == index+1, "queue step #{index}")
    index += 1
    check(c["server_title"] == tracks[index % 3]["title"] && c["owner_title_before"] == old_title, "transition titles #{index}")
    check(c["session_same"] && c["status"] == "applied" && c["error"].nil?, "receiver receipt #{index}")
    check(c["same_connection"] && c["connected"] && c["attaches"] == 0 && c["detaches"] == 0, "connection #{index}")
    previous_receipt, previous_server_finish = c.values_at("receipt_ms", "server_finish_ms")
  end
  check(b["destination"] == index && b["controls"].last["request_ms"] < 1000, "burst destination")
  check(b["player_starts_before_last_receipt"] == 0 && b["destination_metadata_after_last_receipt_ms"] > 0, "deferred metadata")
  check([["stream/start"],["stream/clear"]].include?(b["player_transitions"]) && b["active_wire_format"] == format, "destination stream")
end

bytes = decode("output.flac", "-c:a", "pcm_s16le", "-f", "s16le")
frames = r.fetch("capture_frames")
check(bytes.size == frames*4 && Digest::SHA256.hexdigest(bytes) == r["pcm_sha256"], "whole capture")
samples = bytes.unpack("s<*")
coefs = tracks.to_h do |t|
  hz = t.fetch("frequency_hz")
  [hz, 2*Math.cos(2*Math::PI*hz*8/48_000)]
end
rows = r.fetch("settled")
check(rows.map { |s| s["index"] } == [0]+bursts.map { |b| b["destination"] }, "settled queue sequence")
earliest = 0
rows.each do |s|
  track = tracks[s.fetch("index") % 3]
  check(s["title"] == track["title"] && s["artist"] == track["artist"], "settled track")
  check(s["last_ms"]-s["first_ms"] >= 1050 && s["last_submitted"] > s["first_submitted"], "clock and frames")
  check(s["last_cover"] == s["cover_id"] && s["receiver_png_sha256"] == track["received_png_sha256"] &&
        s["receiver_rgb_sha256"] == track["rgb_sha256"], "settled cover")
  left, right = s.fetch("capture_frame_range")
  start = s.fetch("tone_first_frame")
  check(earliest <= left && left <= start && start+24_000 <= right && right <= frames, "disjoint chronological intervals")
  earliest = right
  power = [start, start+12_000].map { |frame| scores(samples, frame, coefs) }
  target = power.map { |bins| bins.delete(track["frequency_hz"]) }.min
  check(target > 0.93 && power.all? { |bins| bins.values.max < 0.05 } &&
        (target-s["minimum_tone_fraction"]).abs < 0.000006, "settled stereo PCM")
end
order = []
previous = nil
(0..frames-12_000).step(12_000) do |frame|
  hz, score = scores(samples, frame, coefs).max_by { |_, v| v }
  tone = score >= 0.93 ? hz : nil
  order << tone if tone && tone == previous && tone != order.last
  previous = tone
end
check(order == rows.map { |s| tracks[s["index"] % 3]["frequency_hz"] } && order == r["whole_capture_sustained_tones_hz"], "full tone order")
check(r["server_titles"] == rows.map { |s| s["title"] }, "full server title order")
check(r["upstream"] == {"sent"=>10,"unsent"=>0,"malformed"=>0,"session_same"=>true}, "sent counters")
check(r["end_connection"] == {"connected"=>true,"same_connection"=>true,"attaches"=>0,"detaches"=>0}, "final connection")
check(r["stop"] == {"transport"=>"idle","session"=>nil,"cover"=>nil,"now_playing"=>nil}, "clean stop")
puts "Verified ten receiver controls, four ordered bursts, five disjoint digital observations and a clean stop."
