# ABOUTME: Reconstruct paired output cursors from frame edits and independent integer-Hz clocks.
# ABOUTME: Check every chunk and summarize endpoint error over the full virtual run.
require 'json'
require 'zlib'

def require_fact(value, message)
  raise message unless value
end

def distribution(values)
  a = values.map(&:abs).sort
  { first: values.first, final: values.last, peak_abs: a.last,
    p50_abs: a.fetch((a.size*50-1)/100), p95_abs: a.fetch((a.size*95-1)/100),
    p99_abs: a.fetch((a.size*99-1)/100) }
end

def endpoint(frames, hz)
  seconds_us, remainder = (frames * 1_000_000).divmod(hz)
  seconds_us + (remainder.zero? ? 0 : 1)
end

def new_output(hz)
  {hz: hz, cursor: 2*hz + 2880, now: 2_000_000, drop: 0, repeat: 0, pad: 0, min_keep: 1200}
end

def check_output(values, state, k, step, ppm, correction)
  written, play, drop, repeat, pad, next_us = values
  hz, old, now = state.values_at(:hz, :cursor, :now)
  played = (now*hz).div(1_000_000)
  require_fact(old >= played, 'queue ran dry')
  require_fact(drop.between?(0,1199) && repeat >= 0, 'chunk missing')
  require_fact(repeat == 0 || (correction == 1 && ppm > 0), 'unexpected repeat')
  require_fact(drop == 0 || (correction == 1 && ppm < 0), 'unexpected drop')
  # Both initial reports imply a positive lead within the scheduler anchor pad window.
  report = old - played.div([step,1].max)*[step,1].max
  initial_pad = ((62_000*48_000 - report*1_000_000 + 500_000).div(1_000_000))
  require_fact(pad == (k == 1 ? initial_pad : 0), 'anchor padding')
  state[:cursor] = old + 1200 - drop + repeat + pad
  require_fact(state[:cursor] == written && endpoint(written, hz) == play, 'wrong play boundary')
  room_step = [step, 1].max
  room_frame = ([written - 4800, 0].max.div(room_step) + 1) * room_step
  room_at = endpoint(room_frame,hz)
  low = [now + 30, room_at].max
  high = [now + 30, room_at + (step == 0 ? 299 : 1332)].max
  require_fact(next_us.between?(low,high), 'wake outside allowed interval')
  state[:now] = next_us
  state[:drop] += drop
  state[:repeat] += repeat
  state[:pad] += pad
  state[:min_keep] = [state[:min_keep],1200 - drop].min
  [play, next_us-room_at]
end

def summarize(state)
  {hz: state[:hz], dropped_frames: state[:drop], repeated_frames: state[:repeat],
   anchor_padding_frames: state[:pad], minimum_retained_source_frames: state[:min_keep]}
end

results = []
cases = {}
Zlib::GzipReader.open(ARGV.fetch(0)) do |trace|
  raise 'bad header' unless trace.gets.split.size == 17
  trace.each_line do |line|
    row = line.split.map { |field| Integer(field) }
    raise 'bad row' unless row.length == 17
    ppm, step, correct, k, target = row[0,5]
    raise 'bad configuration' unless [-500,0].include?(ppm) && [0,64].include?(step) && [0,1].include?(correct)
    key = [ppm,step,correct]
    s = cases[key] ||= {a: new_output(48_000 + ppm*48/1000), b: new_output(48_000 - ppm*48/1000),
                        errors: [[],[],[]], count: 0, different_wakes: 0}
    s[:count] += 1
    require_fact(k == s[:count] && target == 2_062_000 + 25_000*k, 'server target or chunk order')
    a, wake_a = check_output(row[5,6],s[:a],k,step,ppm,correct)
    b, wake_b = check_output(row[11,6],s[:b],k,step,-ppm,correct)
    s[:different_wakes] += 1 if wake_a != wake_b
    s[:errors].zip([a-target,b-target,a-b]) { |series,val| series << val }
  end
end
require_fact(cases.size == 8,'missing configurations')
cases.each do |(ppm,step,correct),s|
  require_fact(s[:count] == 24_000 && s[:different_wakes] > 0,'duration or identical wake jitter')
  if ppm == -500 && correct == 1
    require_fact(s[:a][:drop] > 0 && s[:b][:repeat] > 0,'no compensating edits')
    control = cases.fetch([ppm,step,0])
    require_fact(s[:errors][2].map(&:abs).max < control[:errors][2].map(&:abs).max, 'control comparison')
  end
  if ppm == 0
    require_fact(s[:errors].all? { |errors| errors.all?(&:zero?) }, 'aligned zero-drift clocks moved')
  end
  results << {ppm: [ppm,-ppm], report_step_frames: step, correction: correct == 1,
              virtual_seconds: 600, paired_chunks: s[:count], different_wake_offsets: s[:different_wakes],
              outputs: [summarize(s[:a]),summarize(s[:b])],
              error_us: %i[a_minus_target b_minus_target a_minus_b].zip(s[:errors].map { |v| distribution(v) }).to_h}
end
puts JSON.pretty_generate(results)
