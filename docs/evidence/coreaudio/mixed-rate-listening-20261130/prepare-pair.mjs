// ABOUTME: Aligns two uninterrupted Mac stereo captures to the excerpt's timing pulses.
// ABOUTME: Writes equal-length lossless float WAVs and checks timing, levels, and channel order.
import { execFileSync } from "node:child_process";
import { existsSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const [fileA, fileB, directory] = process.argv.slice(2);
if (!fileA || !fileB || !directory) throw new Error("Usage: node prepare-pair.mjs RECORDING_A.wav RECORDING_B.wav OUTPUT_DIRECTORY");
const rate = 48000;
const listenFrames = 15 * rate;
const pulseLength = Math.round(0.04 * rate);

const template = Float64Array.from({ length: pulseLength }, (_, i) => {
    const t = i / rate;
    return Math.sin(2 * Math.PI * (500 * t + 65000 * t * t)) * Math.sin(Math.PI * t / 0.04) ** 2;
});

function locatePulse(samples, approximateFrame) {
    let best = { frame: -1, correlation: -1 };
    const first = Math.max(0, approximateFrame - pulseLength);
    const last = Math.min(samples.length / 2 - pulseLength, approximateFrame + pulseLength);
    for (let frame = first; frame <= last; frame++) {
        let dot = 0, signal = 0, reference = 0;
        for (let i = 0; i < pulseLength; i += 4) {
            const value = samples[(frame + i) * 2];
            dot += value * template[i];
            signal += value * value;
            reference += template[i] ** 2;
        }
        const correlation = dot / Math.sqrt(signal * reference);
        if (correlation > best.correlation) best = { frame, correlation };
    }
    if (best.correlation < 0.98) throw new Error("Cannot identify alignment pulse: " + JSON.stringify(best));
    return best;
}

function readCapture(file) {
    const probe = JSON.parse(execFileSync("ffprobe", ["-v", "error", "-show_streams", "-of", "json", file]));
    const [stream] = probe.streams;
    if (probe.streams.length !== 1 || stream.channels !== 2 || Number(stream.sample_rate) !== rate
        || !["pcm_f32le", "pcm_s16le", "pcm_s24le"].includes(stream.codec_name)) {
        throw new Error("Expected one 48 kHz stereo recording losslessly representable as Float32");
    }
    const raw = execFileSync("ffmpeg", ["-v", "error", "-i", file, "-c:a", "pcm_f32le", "-f", "f32le", "-"],
        { maxBuffer: 128 * 1024 * 1024 });
    const samples = new Float32Array(raw.buffer, raw.byteOffset, raw.length / 4);
    let first = 0, last = samples.length / 2 - 1;
    while (first <= last && Math.abs(samples[2 * first]) < 0.01) first++;
    while (last > first && Math.abs(samples[2 * last]) < 0.01) last--;
    const start = locatePulse(samples, first);
    const end = locatePulse(samples, last);
    if (Math.abs(end.frame - start.frame - 16 * rate) > 1) throw new Error("Timing pulses drifted or audio was lost");
    const offset = start.frame + Math.round(0.55 * rate);
    return { audio: samples.subarray(offset * 2, (offset + listenFrames) * 2), start, end };
}

const a = readCapture(fileA);
const b = readCapture(fileB);
const levels = [0, 1].map(channel => {
    let powerA = 0, powerB = 0, dot = 0, peak = 0;
    for (let i = channel; i < a.audio.length; i += 2) {
        const x = a.audio[i], y = b.audio[i];
        powerA += x * x; powerB += y * y; dot += x * y;
        peak = Math.max(peak, Math.abs(x), Math.abs(y));
    }
    const deltaDb = 10 * Math.log10(powerB / powerA);
    const correlation = dot / Math.sqrt(powerA * powerB);
    if (!(Math.abs(deltaDb) < 0.1 && correlation > 0.98 && peak < 1)) {
        throw new Error("Listening comparison has a channel, level, or clipping mismatch");
    }
    return { deltaDb, correlation, peak };
});
const outputs = ["A.wav", "B.wav"].map(name => join(directory, name));
const report = join(directory, "alignment.json");
if ([...outputs, report].some(existsSync)) throw new Error("Use an empty output directory");
for (const [i, capture] of [a, b].entries()) {
    execFileSync("ffmpeg", ["-n", "-v", "error", "-f", "f32le", "-ar", String(rate), "-ac", "2", "-i", "-",
        "-map_metadata", "-1", "-bitexact", "-c:a", "pcm_f32le", "-f", "wav", outputs[i]],
        { input: Buffer.from(capture.audio.buffer, capture.audio.byteOffset, capture.audio.byteLength) });
}
writeFileSync(report, JSON.stringify({
    rate, listenFrames, pulses: [a, b].map(({start, end}) => ({start, end})), levels,
}, null, 2) + "\n", {flag: "wx"});
