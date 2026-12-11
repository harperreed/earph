# ABOUTME: Reconstruct each ALSA capture and tie any missing source frames to owner counters.
# ABOUTME: Verify independent delivery deadlines, recovery, identities, and end states.
require "digest"
require "json"

def check(condition, description)
  raise description unless condition
end

rows = File.readlines(ARGV.fetch(0)).map { |line| JSON.parse(line) }
one = lambda do |event, **keys|
  matches = rows.select { |r| r["event"] == event && keys.all? { |k, v| r[k.to_s] == v } }
  check(matches.size == 1, "expected one #{event} #{keys}")
  matches.first
end
people = one.call("participants")
check(people["authenticated"] == 2 && people["distinct_owners"] == 2, "two receiver identities")
builds = %w[a b].map { |role| one.call("build", role: role).reject { |k, _| k == "role" } }
check(builds.uniq.size == 1, "both processes report the same build")
phases = {"late_start" => 1000, "clear_recovery" => 30000}
pattern = lambda { |first, count| (first...(first + count)).flat_map { |n| [n + 1, ~n & 65535] }.pack("v*") }
%w[a b].each do |role|
  cap = one.call("capture", role: role)
  check(cap["exit_code"] == 0 && cap["frames"].between?(19200, 12582912 / 4), "capture size or exit")
  check(one.call("state", stage: "ready")[role]["phase"] == "awaiting_stream", "ready")
  ended = one.call("state", stage: "ended")[role]
  check(ended["phase"] == "awaiting_stream" && ended["reconnects"] == 0, "end state")
  check(ended["submitted"] == cap["frames"], "owner submitted frames vs capture")
  data = "\0".b * (4 * cap["frames"])
  check(cap["spans"].size == phases.size, "one contiguous surviving span per phase for #{role}")
  warm = one.call("state", stage: "warm_up")[role].fetch("timing")
  check(warm["anchors"] == 1 && warm["dropped_frames"] == 0, "warm-up baseline")
  previous_end = 0
  previous_drops = 0
  phases.each_with_index do |(phase, first), index|
    event = one.call("delivery", phase: phase)
    frames = event.fetch("frames")
    check(event["first"] == first && frames == 19200 && event["chunk_frames"] == 1200, "source format")
    check(Digest::SHA256.hexdigest(pattern.call(first, frames)) == event["source_sha256"], "source digest")
    file, source, length = cap["spans"][index]
    ahead = event["issued_ahead_us"].fetch(role)
    late = role == "b" && index.zero?
    check(ahead.size == 16 && (late ? ahead.first < -43000 : ahead.min > 0), "delivery deadline #{phase} #{role}")
    missing = source - first
    check((late ? missing.between?(1, frames - 1) : missing.zero?) && length == frames - missing, "surviving suffix")
    check(file >= previous_end && file + length <= cap["frames"], "span bounds")
    previous_end = file + length
    data[file * 4, length * 4] = pattern.call(source, length)
    state = one.call("state", stage: phase)[role]
    timing = state.fetch("timing")
    check(state["phase"] == "streaming" && state["source"] == "sendspin" && !state["muted"], "source and phase")
    check(state["transport"] == "playing" && timing["correction"] == "none", "transport and correction")
    check(timing["underruns"] == 0 && timing["resyncs"] == 0, "unexpected underrun or resync")
    check(timing["anchors"] == index + 2 && state["reconnects"] == 0, "anchors and reconnects")
    check(timing["dropped_frames"] - previous_drops == missing, "counter vs capture #{role} #{phase}")
    previous_drops = timing["dropped_frames"]
  end
  check(ended["timing"]["dropped_frames"] == previous_drops, "unexpected drops at stream end")
  check(Digest::SHA256.hexdigest(data) == cap["sha256"], "entire file digest #{role}")
end
puts "Verified both complete PCM captures, counted late prefix, on-time healthy peer, and fresh anchor after clear."
