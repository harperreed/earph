// ABOUTME: Generates an original stereo music excerpt for the Mac mixed-rate listening comparison.
// ABOUTME: Adds two alignment pulses outside the listening interval and writes a 44.1 kHz PCM WAV.
import { writeFileSync } from "node:fs";

if (process.argv.length !== 3) throw new Error("Usage: node make-excerpt.mjs OUTPUT.wav");
const rate = 44100;
const beat = 0.45;
const bars = 8;
const musicStart = 1;
const musicEnd = musicStart + bars * 4 * beat + 0.6;
const frames = Math.round((musicEnd + 1) * rate);
const left = new Float64Array(frames);
const right = new Float64Array(frames);
const tau = 2 * Math.PI;
const hz = note => 440 * 2 ** ((note - 69) / 12);

function voice(start, length, pan, sample) {
    const first = Math.round(start * rate);
    const count = Math.round(length * rate);
    const l = Math.sqrt((1 - pan) / 2);
    const r = Math.sqrt((1 + pan) / 2);
    for (let i = 0; i < count; i++) {
        const value = sample(i / rate) * Math.min(1, i / 40, (count - i) / 140);
        left[first + i] += l * value;
        right[first + i] += r * value;
    }
}

function pluck(start, note, pan, gain, decay) {
    const f = hz(note);
    voice(start, decay * 5, pan, t => {
        const phase = tau * f * t;
        return gain * Math.exp(-t / decay) * (Math.sin(phase)
            + 0.3 * Math.exp(-t * 8) * Math.sin(2 * phase)
            + 0.17 * Math.exp(-t * 21) * Math.sin(5 * phase));
    });
}

let seed = 0x51a7;
function noise() {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    return seed / 2 ** 31 - 1;
}

const chords = [[50, 57, 60, 65], [46, 53, 57, 62], [53, 60, 64, 67], [48, 55, 58, 64]];
for (let bar = 0; bar < bars; bar++) {
    const chord = chords[bar % chords.length];
    const start = musicStart + bar * 4 * beat;
    for (let i = 0; i < 8; i++) {
        const hit = start + i * beat / 2;
        const note = chord[[0, 2, 1, 3, 2, 1, 3, 2][i]] + (bar % 2 ? 12 : 0);
        pluck(hit, note, i % 2 ? 0.38 : -0.38, i % 2 ? 0.12 : 0.17, 0.135);
        let previous = 0;
        voice(hit, 0.065, 0.5, t => {
            const current = noise();
            const bright = (current - previous) * 0.5;
            previous = current;
            return bright * Math.exp(-t * 85) * (i % 2 ? 0.075 : 0.045);
        });
    }
    for (const offset of [0, 2, 3.5]) {
        const hit = start + offset * beat;
        pluck(hit, chord[0] - 12, 0, 0.27, 0.13);
        voice(hit, 0.22, 0, t => 0.23 * Math.exp(-21 * t) *
            Math.sin(tau * (47 * t + 1.8 * (1 - Math.exp(-40 * t)))));
    }
    for (const offset of [1, 3]) {
        voice(start + offset * beat, 0.13, -0.17, t =>
            Math.exp(-41 * t) * (0.13 * noise() + 0.055 * Math.sin(tau * 184 * t)));
    }
}
for (const start of [0.45, musicEnd + 0.45]) {
    voice(start, 0.04, 0, t => 0.2 * Math.sin(tau * (500 * t + 65000 * t * t))
        * Math.sin(Math.PI * t / 0.04) ** 2);
}

const wav = Buffer.alloc(44 + frames * 4);
wav.write("RIFF"); wav.writeUInt32LE(wav.length - 8, 4); wav.write("WAVEfmt ", 8);
wav.writeUInt32LE(16, 16); wav.writeUInt16LE(1, 20); wav.writeUInt16LE(2, 22);
wav.writeUInt32LE(rate, 24); wav.writeUInt32LE(rate * 4, 28);
wav.writeUInt16LE(4, 32); wav.writeUInt16LE(16, 34);
wav.write("data", 36); wav.writeUInt32LE(frames * 4, 40);
for (let i = 0; i < frames; i++) {
    for (const [channel, value] of [left[i], right[i]].entries()) {
        if (!Number.isFinite(value) || Math.abs(value) >= 1) throw new Error("Invalid sample");
        wav.writeInt16LE(Math.round(32767 * value), 44 + i * 4 + channel * 2);
    }
}
writeFileSync(process.argv[2], wav, { flag: "wx" });
