# ABOUTME: Reconstruct each full PCM capture from its size, marker positions and source pattern.
# ABOUTME: Check receiver state, reported timing, delivery jitter and signed file offsets.
require "digest"
require "json"

path = ARGV.fetch(0) { abort "usage: ruby verify.rb OBSERVATIONS_JSONL" }
rows = File.readlines(path).map { |line| JSON.parse(line) }
by_event = rows.group_by { |row| row.fetch("event") }
get = lambda do |name|
  matches = by_event.fetch(name)
  raise "duplicate #{name}" unless matches.size == 1
  matches.first
end
indexed = lambda do |event, key, required|
  matches = by_event.fetch(event)
  raise "missing or duplicate #{event}" unless matches.map { |row| row.fetch(key) }.sort == required.sort
  matches.to_h { |row| [row.fetch(key), row] }
end

phases = { "before_clear" => 1000, "after_clear" => 30000 }
roles = %w[a b]
states = indexed.call("state", "stage", %w[ready before_clear_during before_clear after_clear_during after_clear ended])
segments = indexed.call("segment", "tag", phases.keys)
builds = indexed.call("running_build", "role", roles)
captures = get.call("captures")
result = get.call("result")
raise "receiver identities" unless result["distinct_authenticated_clients"] == 2 && result["distinct_owners"] == 2
raise "receiver declaration" unless roles.all? { |role| result["available"].fetch(role).positive? }
raise "build identities" unless builds["a"].fetch("source_inputs_sha256") == builds["b"].fetch("source_inputs_sha256")

offsets = {}
roles.each do |role|
  capture = captures.fetch(role)
  frames = capture.fetch("capture_frames")
  raise "output size exceeds capture limit" unless frames.between?(48000, 12582912 / 4)
  raise "joined receiver" unless states["ready"].fetch(role)["phase"] == "awaiting_stream"
  raise "receiver after end" unless states["ended"].fetch(role)["phase"] == "awaiting_stream"
  bytes = "\0".b * (frames * 4)
  previous_end = 0

  phases.each do |tag, first|
    source = (first...(first + 24000)).flat_map { |n| [(n + 1) & 65535, (~n) & 65535] }.pack("v*")
    digest = Digest::SHA256.hexdigest(source)
    marker = capture.fetch("markers").fetch(tag)
    sent = segments.fetch(tag)
    raise "marker integrity" unless marker["matches"] == 1 && marker["sha256"] == digest && sent["source_sha256"] == digest
    raise "source length" unless sent["frames"] == 24000
    delivery = sent.fetch("per_chunk_extra_send_delay_us").fetch(role)
    raise "chunk count" unless delivery.size == 24
    if role == "b"
      (2...24).step(4) { |i| raise "missing delivery delay" if delivery.fetch(i) < 12000 }
    end
    pos = marker.fetch("frame") * 4
    raise "missing or overlapping marker" unless pos.between?(previous_end, bytes.bytesize - source.bytesize)
    bytes[pos, source.bytesize] = source
    previous_end = pos + source.bytesize
    (offsets[tag] ||= {})[role] = pos / 4
    during = states.fetch(tag + "_during").fetch(role)
    timing = states.fetch(tag).fetch(role).fetch("timing")
    raise "receiver source" unless during["source"] == "sendspin" && during["muted"] == false
    raise "receiver state" unless during["transport"] == "playing" && during["phase"] == "streaming"
    raise "timing scope" unless timing["qualification"] == "unqualified" && timing["correction"] == "none"
    raise "lost playback" unless %w[dropped_frames underruns late_chunks resyncs].all? { |k| timing[k] == 0 }
    raise "reconnect" unless during["reconnects"] == 0 && states["ended"][role]["reconnects"] == 0
    raise "anchor count" unless timing["anchors"] == (tag == "before_clear" ? 1 : 2)
  end
  raise "capture SHA-256" unless Digest::SHA256.hexdigest(bytes) == capture["capture_sha256"]
  raise "capture readback" unless capture["entire_capture_reconstructed"] && capture["cli_exit"] == 0
end
differences = offsets.transform_values { |v| v.fetch("b") - v.fetch("a") }
raise "pair offsets" unless differences == result.fetch("b_minus_a_file_frame_index")
raise "relative interval" unless differences["after_clear"] - differences["before_clear"] == result.fetch("after_minus_before_index_difference_frames")
puts "Verified two complete PCM captures, four marker positions, receiver states, delivery jitter and signed file offsets."
