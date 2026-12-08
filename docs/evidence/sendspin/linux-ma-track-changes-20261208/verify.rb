# ABOUTME: Verify the 25 recorded queue positions against decoded Linux output and artwork.
# ABOUTME: Check the server connection, playback clocks, delayed picture and final idle state.
require "digest"
require "json"
require "open3"

Dir.chdir(__dir__)
record = JSON.parse(File.read("track-changes.json"))
def check(condition, label)
  raise "Verification failed for #{label}" unless condition
end

def decode(file, *options)
  bytes, error, status = Open3.capture3("ffmpeg", "-nostdin", "-v", "error", "-threads", "1",
                                        "-i", file, "-threads", "1", *options, "pipe:1", binmode: true)
  raise "#{file} decode failed: #{error}" unless status.success?
  bytes
end

def sha(data)
  Digest::SHA256.hexdigest(data)
end

# Read both quarter-second windows and both channels; fit each recorded candidate frequency.
def fractions(pcm, first_frame, basis)
  [0, 12_000].product([0, 1]).map do |offset, channel|
    samples = pcm.byteslice(4 * (first_frame + offset), 48_000).unpack("s<*")
    values = (0...12_000).step(8).map { |i| samples[2*i + channel] }
    energy = values.sum { |v| v*v }
    return 0 if energy < 10_000 * values.size
    2 * basis.sum { |wave| wave.zip(values).sum { |a, b| a*b } ** 2 } / (energy * values.size)
  end.min
end

tracks = record.fetch("tracks")
check(tracks.size == 3 && tracks.map { |t| t["frequency_hz"] } == [303, 506, 777], "source tones")
sources = tracks.map { |t| decode("art/#{t['file_prefix']}-source.png", "-pix_fmt", "rgb24", "-f", "rawvideo") }
tracks.each_with_index do |t, i|
  wire_file = "art/#{t['file_prefix']}-wire.png"
  wire_png = File.binread(wire_file)
  wire = decode(wire_file, "-pix_fmt", "rgb24", "-f", "rawvideo")
  received_file = "art/#{t['file_prefix']}-received.png"
  received = decode(received_file, "-pix_fmt", "rgb24", "-f", "rawvideo")
  check(wire.size == 256*256*3 && wire == received && sha(wire) == t["rgb_sha256"], "wire and received pixels #{i}")
  check(sha(File.binread(received_file)) == t["received_png_sha256"], "receiver PNG #{i}")
  check(sha(sources[i]) == t["source_rgb_sha256"], "source pixels #{i}")
  errors = sources.map { |s| wire.bytes.zip(s.bytes).sum { |a, b| (a-b).abs }.fdiv(wire.size) }
  check(errors[i].round(2) == t["mean_source_pixel_error"] && errors.sort[1] > errors[i]+10, "source artwork #{i}")
  offset = 0
  t.fetch("wire_parts").each do |part|
    body = wire_png.byteslice(offset, part.fetch("payload_bytes"))
    check(sha([part.fetch("type"), 0].pack("CC") + body) == part["packet_sha256"], "wire fragment #{i} at #{offset}")
    offset += body.bytesize
  end
  check(offset == wire_png.bytesize, "complete wire file #{i}")
end

pcm = decode("output.flac", "-c:a", "pcm_s16le", "-f", "s16le")
check(pcm.size == record.fetch("capture_frames")*4 && sha(pcm) == record["pcm_sha256"], "complete PCM")
basis = tracks.to_h do |t|
  hz = t.fetch("frequency_hz")
  [hz, [:cos, :sin].map { |f| (0...12_000).step(8).map { |n| Math.public_send(f, 2*Math::PI*hz*n/48_000) } }]
end
rows = record.fetch("entries")
check(rows.size == 25, "queue length")
late_art = []
rows.each_with_index do |row, i|
  track = tracks[i % 3]
  check(row["server_index"] == i && row["command"] == (i.zero? ? "play" : "next"), "queue index #{i}")
  check(row["server_title"] == track["title"] && row["title"] == track["title"] && row["artist"] == track["artist"], "tags #{i}")
  check(row["same_server_connection"] && row["attaches"] == 0 && row["detaches"] == 0 && row["session"] == 1, "connection #{i}")
  check(row["last_ms"] >= row["first_ms"]+1050 && row["last_submitted"] > row["first_submitted"], "clock #{i}")
  check(row["last_cover_id"] == row["cover_id"] && row["wire_rgb_sha256"] == row["rgb_sha256"], "final cover read #{i}")
  check(row["rgb_sha256"] == track["rgb_sha256"] && row["received_png_sha256"] == track["received_png_sha256"], "cover #{i}")
  late_art << i if i.positive? && row["first_cover_id"] == rows[i-1]["cover_id"]
  earliest_frame = i.zero? ? 0 : rows[i-1].fetch("last_capture_frame")
  check(row.fetch("first_capture_frame") >= earliest_frame, "out-of-order capture interval #{i}")
  start = row.fetch("tone_first_frame")
  check(row["first_capture_frame"] <= start && start+24_000 <= row["last_capture_frame"] && row["last_capture_frame"] <= pcm.size/4, "PCM interval #{i}")
  scores = basis.transform_values { |waves| fractions(pcm, start, waves) }
  wanted = scores.delete(track.fetch("frequency_hz"))
  check(wanted > 0.93 && scores.values.max < 0.05 && (wanted-row["minimum_tone_fraction"]).abs < 0.000006, "stereo tone #{i}")
end
check(late_art == [4] && late_art == record["first_read_with_previous_cover"], "delayed cover")
check(record["end_connection"] == {"connected"=>true,"same_connection"=>true,"attaches"=>0,"detaches"=>0}, "final server connection")
check(record["stop"] == {"transport"=>"idle","session"=>nil,"cover"=>nil,"now_playing"=>nil}, "stop")
puts "Verified 24 Next commands, 25 titles, artists, clocks, covers and stereo tones; one connection and clean stop."
