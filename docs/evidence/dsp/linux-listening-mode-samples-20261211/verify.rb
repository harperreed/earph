#!/usr/bin/env ruby
# ABOUTME: Compares the recorded Linux ALSA captures with direct stereo convolution.
# ABOUTME: Writes the independent reference and four captures into a new private directory.
require "digest"
require "json"
require "rubygems/package"
require "stringio"
require "zlib"

def digest(bytes)
  Digest::SHA256.hexdigest(bytes)
end

def wav_payload(bytes, encoding, bits)
  header = bytes.byteslice(0, 44)
  raise "expected a RIFF/WAVE fixture" unless header&.start_with?("RIFF") && header[8, 8] == "WAVEfmt "
  raise "expected a single PCM format chunk" unless header[16, 4].unpack1("V") == 16
  width = bits / 8 * 2
  format = [encoding, 2, 48_000, 48_000 * width, width, bits]
  raise "unexpected stereo sample format" unless header[20, 16].unpack("vvVVvv") == format
  size = header[40, 4].unpack1("V")
  raise "invalid WAV data size" unless header[36, 4] == "data" && size == bytes.bytesize - 44
  raise "invalid RIFF size" unless header[4, 4].unpack1("V") == bytes.bytesize - 8
  bytes.byteslice(44, size)
end

def reference(source, fir)
  samples = wav_payload(source, 1, 24).each_byte.each_slice(3).map do |lo, mid, hi|
    (lo | mid << 8 | hi << 16) - ((hi & 128) << 17)
  end
  taps = wav_payload(fir, 3, 64).unpack("E*").each_slice(2).to_a
  raise "fixture size differs" unless samples.size == 2 * 1025 && taps.size == 3
  result = Array.new(1025 + 256 + taps.size - 1) { [0.0, 0.0] }
  samples.each_slice(2).with_index do |stereo, frame|
    taps.each_with_index do |coefficients, tap|
      2.times { |channel| result[256 + frame + tap][channel] += stereo[channel] * coefficients[channel] }
    end
  end
  result.flatten.map { |sample| [(sample * 0.01).round].pack("l<").byteslice(0, 3) }.join
end

abort "Usage: ruby verify.rb NEW_OUTPUT_DIRECTORY" unless ARGV.size == 1
record = JSON.parse(File.read(File.join(__dir__, "performance.json")))
archive = File.binread(File.join(__dir__, "captures.tar.gz"), 65_537)
raise "archive digest differs" unless digest(archive) == record.fetch("captures_archive_sha256")
modes = [["quality_focused", 1024, 4096], ["balanced", 512, 4096],
         ["low_latency", 256, 4096], ["low_latency", 256, 256]]
names = ["source.wav", "fir.wav"] + modes.map { |mode, _, buffer| "#{mode}-#{buffer}/output.pcm" }
tar = Zlib::GzipReader.wrap(StringIO.new(archive)) { |gzip| gzip.read(65_537) }
raise "archive grew beyond the fixture bound" if tar.size > 65_536
members = {}
Gem::Package::TarReader.new(StringIO.new(tar)) do |stream|
  stream.each do |entry|
    name = entry.full_name
    raise "unexpected capture member" unless entry.file? && names.include?(name) && !members.key?(name)
    members[name] = entry.read
  end
end
raise "incomplete capture archive" unless members.keys.sort == names.sort
fixture = record.fetch("fixture")
raise "source digest differs" unless digest(members["source.wav"]) == fixture.fetch("source_sha256")
raise "FIR digest differs" unless digest(members["fir.wav"]) == fixture.fetch("fir_sha256")
expected = reference(members["source.wav"], members["fir.wav"])
raise "reference digest differs" unless digest(expected) == fixture.fetch("expected_output_sha256")
trials = record.fetch("trials")
raise "expected four trials" unless trials.size == modes.size
trials.zip(modes).each do |trial, (mode, ceiling, buffer)|
  fields = %w[mode max_graph_latency_frames alsa_buffer_frames graph_latency_frames graph_quantum_frames
              alsa_period_frames source_gain_db frames applied_muted consent_at_application differing_samples]
  expected_fields = [mode, ceiling, buffer, 256, 64, 64, -40.0, 1283, true, false, 0]
  raise "unexpected recorded settings for #{mode}" unless trial.values_at(*fields) == expected_fields
  member = "#{mode}-#{buffer}/output.pcm"
  raise "unexpected capture for #{mode}" unless trial.fetch("capture_member") == member
  actual = members.fetch(member)
  raise "capture digest differs for #{mode}" unless digest(actual) == trial.fetch("capture_sha256")
  raise "sample mismatch in #{member}" unless actual == expected
end

File.umask(0o077)
destination = ARGV.first
Dir.mkdir(destination, 0o700)
File.binwrite(File.join(destination, "reference.pcm"), expected)
members.each do |name, data|
  path = File.join(destination, name)
  Dir.mkdir(File.dirname(path)) if name.include?("/")
  File.binwrite(path, data)
end
puts "PASS: four captures each match 1,283 stereo frames (2,566 samples)."
puts "SHA-256 #{digest(expected)}"
