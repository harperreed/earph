# ABOUTME: Derive the expected captured SHA-256 directly from the authored stereo signal and FIR.
# ABOUTME: Pass seconds and optionally a completed comparator receipt to verify its digest.
require 'digest'
require 'json'
seconds=Integer(ARGV.fetch(0))
raise 'duration is outside the generated marker range' unless (1..7200).cover?(seconds)
def pair(index)
  [((index*79)%257-128)*88, ((index*41)%257-128)*64]
end
def source(index)
  return [0,0] if index<0
  second, offset=index.divmod(48000)
  return [4*second,-4*second] if offset.zero?
  pair(index)
end
def mixed(a,b)
  [a[0]/2+b[0]/4, a[1]/2+b[1]/4]
end
period=(0...257).map{|i|mixed(pair(i-256),pair(i-4351))}.flatten.pack('s<*')
base=period*188
hash=Digest::SHA256.new
seconds.times do |s|
  origin=s*48000
  out=base.byteslice((origin%257)*4,48000*4)
  patch=s.zero? ? (0..4351) : [256,4351]
  patch.each do |offset|
    frame=origin+offset
    out[offset*4,4]=mixed(source(frame-256),source(frame-4351)).pack('s<*')
  end
  hash.update(out)
end
result={seconds:seconds, frames:seconds*48000, expected_pcm_sha256:hash.hexdigest}
if ARGV[1]
  saved=JSON.parse(File.read(ARGV[1]))
  raise 'count or digest differs' unless saved['frames']==result[:frames] && saved['capture_sha256']==result[:expected_pcm_sha256]
end
puts JSON.pretty_generate(result)
