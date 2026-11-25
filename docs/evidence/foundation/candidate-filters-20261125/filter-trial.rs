// ABOUTME: Prepares a 512-point RustFFT FIR and renders caller-supplied mono f64 samples.
// ABOUTME: Writes the finite input-length interval and carries overlap across each 256-frame block.
use rustfft::{FftPlanner, num_complex::Complex64};
use std::{env, error::Error, fs, path::Path};

fn samples(path: &Path) -> Result<Vec<f64>, Box<dyn Error>> {
    let raw = fs::read(path)?;
    if !raw.len().is_multiple_of(8) {
        return Err("incomplete f64 sample".into());
    }
    Ok(raw
        .chunks_exact(8)
        .map(|s| f64::from_le_bytes(s.try_into().unwrap()))
        .collect())
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [input, taps, output] = args.as_slice() else {
        return Err("usage: filter-trial INPUT.f64le TAPS.f64le OUTPUT.f64le".into());
    };
    let input = samples(Path::new(input))?;
    let taps = samples(Path::new(taps))?;
    const BLOCK: usize = 256;
    const FFT: usize = 512;
    if taps.is_empty() || taps.len() > FFT - BLOCK + 1 {
        return Err("FIR must have 1 through 257 taps".into());
    }
    let mut planner = FftPlanner::<f64>::new();
    let forward = planner.plan_fft_forward(FFT);
    let inverse = planner.plan_fft_inverse(FFT);
    let mut kernel = vec![Complex64::default(); FFT];
    for (bin, &tap) in kernel.iter_mut().zip(&taps) {
        bin.re = tap;
    }
    forward.process(&mut kernel);
    let mut result = vec![0.0; input.len() + taps.len() - 1];
    let mut work = vec![Complex64::default(); FFT];
    for (index, block) in input.chunks(BLOCK).enumerate() {
        work.fill(Complex64::default());
        for (bin, &sample) in work.iter_mut().zip(block) {
            bin.re = sample;
        }
        forward.process(&mut work);
        for (bin, coefficient) in work.iter_mut().zip(&kernel) {
            *bin *= coefficient;
        }
        inverse.process(&mut work);
        for (sum, bin) in result[index * BLOCK..]
            .iter_mut()
            .zip(&work[..block.len() + taps.len() - 1])
        {
            *sum += bin.re / FFT as f64;
        }
    }
    let bytes: Vec<_> = result[..input.len()]
        .iter()
        .flat_map(|sample| sample.to_le_bytes())
        .collect();
    fs::write(output, bytes)?;
    Ok(())
}
