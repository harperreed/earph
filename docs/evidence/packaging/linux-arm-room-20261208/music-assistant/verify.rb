#!/usr/bin/env ruby
# ABOUTME: Verify the ARM64 guest audio excerpts and the two Room cover identities.
# ABOUTME: Compare both captured channels with the queued tones and read the retained cover pixels.
require "digest"
require "json"
require "open3"

Dir.chdir(__dir__)
def check(condition, label)
  abort "Failed: #{label}" unless condition
end

def decode(file, options)
  bytes, errors, status = Open3.capture3("ffmpeg", "-nostdin", "-loglevel", "error", "-i", file, *options, "pipe:1", binmode: true)
  abort "#{file}: #{errors}" unless status.success?
  bytes
end

def fraction(channel, hz)
  energy = channel.sum { |v| v * v }
  return 0.0 if energy.zero?
  x = y = 0.0
  channel.each_with_index do |sample, i|
    angle = 2 * Math::PI * hz * i / 48_000
    x += sample * Math.cos(angle)
    y += sample * Math.sin(angle)
  end
  2 * (x * x + y * y) / (channel.size * energy)
end

receipt = JSON.parse(File.read("receipt.json"))
package = JSON.parse(File.read("../package-check.json")).fetch("package")
check(package.fetch("sha256") == receipt.fetch("package_sha256"), "release digest")
raw = decode("windows.flac", %w[-f s16le -c:a pcm_s16le])
check(raw.bytesize == 96_000, "two quarter-second stereo windows")
check(Digest::SHA256.hexdigest(raw) == receipt.fetch("windows_pcm_sha256"), "captured PCM digest")
tracks = receipt.fetch("tracks")
check(tracks.size == 2, "two tracks")
check(tracks.map { |t| t.fetch("owner_session_sha256") }.uniq.size == 1, "same owner and session")
check(tracks.map { |t| t.fetch("cover_id") }.uniq.size == 2, "distinct cover IDs")
tracks.each_with_index do |t, index|
  check(t.fetch("queue_index") == index, "queue index")
  check(t.fetch("last_position_ms") > t.fetch("first_position_ms") + 500, "progress")
  check(t.fetch("server_clock_anchored"), "anchored clock")
  hz = [303, 506].fetch(index)
  window = raw.byteslice(index * 48_000, 48_000)
  check(Digest::SHA256.hexdigest(window) == t.fetch("window_sha256"), "window digest")
  channels = window.unpack("s<*").each_slice(2).to_a.transpose
  channels.each do |channel|
    check(fraction(channel, hz) > 0.93, "#{hz} Hz on both channels")
    check(fraction(channel, [506, 303].fetch(index)) < 0.05, "other track tone")
  end
  pixels = decode(t.fetch("archived_wire_png"), %w[-frames:v 1 -pix_fmt rgb24 -f rawvideo])
  check(pixels.bytesize == 256 * 256 * 3, "cover pixel count")
  digest = Digest::SHA256.hexdigest(pixels)
  check(digest == t.fetch("room_cover_rgb_sha256") && digest == t.fetch("ma_wire_rgb_sha256"), "wire and Room cover pixels")
end
check(receipt.fetch("next").values_at("issued_by", "same_connection", "attaches", "detaches") == ["Music Assistant", true, 0, 0], "server Next")
check(receipt.fetch("leave").values_at("room_phase", "observation_ms") == ["idle", 750], "Room Leave")
puts "Verified ARM64 package, two stereo tones, matching covers, advancing positions, connection continuity and Leave."
