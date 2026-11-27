// ABOUTME: Exercises real file decoding, exact seeks, and malformed inputs.
// ABOUTME: Uses generated integer signals with independently known samples.
use earph_core::{ErrorCode, ids::Epochs};
use earph_media::LocalFile;
use std::{fs, path::PathBuf};

fn directory() -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/media-tests")
        .join(format!(
            "{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
    fs::create_dir_all(&path).unwrap();
    path
}

fn sample(index: usize, bits: u16) -> i32 {
    let limit = 1_i64 << (bits - 1);
    ((index as i64 * 7919 % (2 * limit)) - limit) as i32
}

fn wave(name: &str, bits: u16, channels: u16, frames: usize) -> PathBuf {
    let path = directory().join(name);
    let size = frames * channels as usize * (bits / 8) as usize;
    let mut bytes = Vec::new();
    bytes.extend(b"RIFF");
    bytes.extend((36 + size as u32).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16_u32.to_le_bytes());
    bytes.extend(1_u16.to_le_bytes());
    bytes.extend(channels.to_le_bytes());
    bytes.extend(48000_u32.to_le_bytes());
    bytes.extend((48000 * channels as u32 * (bits / 8) as u32).to_le_bytes());
    bytes.extend((channels * bits / 8).to_le_bytes());
    bytes.extend(bits.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend((size as u32).to_le_bytes());
    for i in 0..frames * channels as usize {
        bytes.extend(&sample(i, bits).to_le_bytes()[..(bits / 8) as usize]);
    }
    fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn wav_integer_samples_frames_and_seek_are_exact() {
    for bits in [16, 24, 32] {
        for channels in [1, 2] {
            let path = wave(&format!("{bits}-{channels}.wav"), bits, channels, 8199);
            let original = fs::read(&path).unwrap();
            let mut file = LocalFile::open(&path, Epochs::default()).unwrap();
            assert_eq!(file.total_frames(), 8199);
            let mut frames = 0;
            while let Some(block) = file.next_block().unwrap() {
                assert_eq!(block.header().frame_position, frames);
                for i in 0..block.header().frame_count as usize * channels as usize {
                    assert_eq!(
                        block.integer_sample(i),
                        Some(sample(frames as usize * channels as usize + i, bits) as i64)
                    );
                }
                frames += block.header().frame_count;
            }
            assert_eq!(frames, 8199);
            let epochs = Epochs {
                session: 1,
                stream: 3,
            };
            file.seek(4097, epochs).unwrap();
            let block = file.next_block().unwrap().unwrap();
            assert_eq!(block.header().epochs, epochs);
            assert_eq!(block.header().frame_position, 4097);
            assert_eq!(
                block.integer_sample(0),
                Some(sample(4097 * channels as usize, bits) as i64)
            );
            assert_eq!(fs::read(path).unwrap(), original);
        }
    }
}

#[test]
fn missing_truncated_and_multichannel_files_fail_with_typed_errors() {
    let missing = LocalFile::open(&directory().join("absent"), Epochs::default())
        .err()
        .unwrap();
    assert_eq!(missing.code, ErrorCode::AssetInvalid);
    assert!(missing.message.contains("File not found"), "{missing}");
    let unreadable = wave("empty.wav", 16, 2, 4);
    std::fs::write(&unreadable, []).unwrap();
    let invalid = LocalFile::open(&unreadable, Epochs::default())
        .err()
        .unwrap();
    assert_eq!(invalid.code, ErrorCode::AssetInvalid);
    assert_ne!(missing.message, invalid.message);
    let multi = wave("six-channel.wav", 24, 6, 40);
    let surround = LocalFile::open(&multi, Epochs::default()).err().unwrap();
    assert_eq!(surround.code, ErrorCode::FormatUnsupported);
    assert!(surround.message.contains("mono or stereo"), "{surround}");
    let eight_bit = wave("eight-bit.wav", 8, 2, 40);
    let depth = LocalFile::open(&eight_bit, Epochs::default())
        .err()
        .unwrap();
    assert_eq!(depth.code, ErrorCode::FormatUnsupported);
    assert!(
        depth.message.contains("16, 24 or 32 bits per sample"),
        "{depth}"
    );
    let path = wave("truncated.wav", 24, 2, 8199);
    let mut bytes = fs::read(&path).unwrap();
    bytes.truncate(bytes.len() - 99);
    fs::write(&path, bytes).unwrap();
    let failed = match LocalFile::open(&path, Epochs::default()) {
        Err(_) => true,
        Ok(mut file) => loop {
            match file.next_block() {
                Err(_) => break true,
                Ok(None) => break false,
                _ => {}
            }
        },
    };
    assert!(
        failed,
        "truncated payload must never report a complete render"
    );
}

#[test]
fn dop_carrier_is_rejected_before_exposing_pcm() {
    let path = wave("dop.wav", 24, 2, 40);
    let mut bytes = fs::read(&path).unwrap();
    for frame in 0..40 {
        for ch in 0..2 {
            bytes[44 + frame * 6 + ch * 3 + 2] = if frame % 2 == 0 { 0x05 } else { 0xfa };
        }
    }
    fs::write(&path, bytes).unwrap();
    assert_eq!(
        LocalFile::open(&path, Epochs::default())
            .err()
            .unwrap()
            .code,
        ErrorCode::FidelityPolicyConflict
    );
}

#[test]
fn lossless_containers_and_seek_match_original_integers() {
    for bits in [16, 24, 32] {
        let source = wave(&format!("source-{bits}.wav"), bits, 2, 8199);
        for extension in ["flac", "aiff"] {
            if bits == 32 && extension == "flac" {
                continue;
            } // FFmpeg 6 encodes FLAC at up to 24 bits.
            let path = source.with_extension(extension);
            let codec = if extension == "flac" {
                "flac".to_owned()
            } else {
                format!("pcm_s{bits}be")
            };
            let result = std::process::Command::new("ffmpeg")
                .args(["-nostdin", "-v", "error", "-y", "-i"])
                .arg(&source)
                .args(["-c:a", &codec])
                .arg(&path)
                .output()
                .expect("install FFmpeg to generate lossless acceptance fixtures");
            assert!(
                result.status.success(),
                "fixture producer: {}",
                String::from_utf8_lossy(&result.stderr)
            );
            let mut file = LocalFile::open(&path, Epochs::default()).unwrap();
            let mut frames = 0;
            while let Some(block) = file.next_block().unwrap() {
                for i in 0..block.header().frame_count as usize * 2 {
                    assert_eq!(
                        block.integer_sample(i),
                        Some(sample(frames * 2 + i, bits) as i64)
                    );
                }
                frames += block.header().frame_count as usize;
            }
            assert_eq!(frames, 8199);
            for frame in [0, 1, 4097, 8198, 8199] {
                file.seek(
                    frame,
                    Epochs {
                        session: 2,
                        stream: frame + 1,
                    },
                )
                .unwrap();
                let block = file.next_block().unwrap();
                if frame == 8199 {
                    assert!(block.is_none());
                } else {
                    let block = block.unwrap();
                    assert_eq!(block.header().frame_position, frame);
                    assert_eq!(
                        block.integer_sample(0),
                        Some(sample(frame as usize * 2, bits) as i64)
                    );
                }
            }
        }
    }
}

#[test]
fn dop_in_a_32_bit_container_is_rejected() {
    let path = wave("dop-32.wav", 32, 2, 40);
    let mut bytes = fs::read(&path).unwrap();
    for frame in 0..40 {
        for ch in 0..2 {
            bytes[44 + frame * 8 + ch * 4 + 3] = if frame % 2 == 0 { 0x05 } else { 0xfa };
        }
    }
    fs::write(&path, bytes).unwrap();
    assert_eq!(
        LocalFile::open(&path, Epochs::default())
            .err()
            .expect("DoP must fail before PCM exposure")
            .code,
        ErrorCode::FidelityPolicyConflict
    );
}

fn flac(name: &str) -> PathBuf {
    let wav = wave(&format!("{name}.wav"), 16, 2, 8199);
    let path = wav.with_extension("flac");
    let output = std::process::Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-y", "-i"])
        .arg(wav)
        .arg(&path)
        .output()
        .unwrap();
    assert!(output.status.success());
    path
}

#[test]
fn a_forged_short_frame_count_cannot_hide_audio() {
    let path = flac("short-count");
    let mut bytes = fs::read(&path).unwrap();
    let info = u64::from_be_bytes(bytes[18..26].try_into().unwrap());
    bytes[18..26].copy_from_slice(&((info & !((1_u64 << 36) - 1)) | 4608).to_be_bytes());
    fs::write(&path, bytes).unwrap();
    let mut file = LocalFile::open(&path, Epochs::default()).unwrap();
    assert!(file.next_block().unwrap().is_some());
    assert_eq!(
        file.next_block().expect_err("extra frames must fail").code,
        ErrorCode::AssetInvalid
    );
}

#[test]
fn oversized_container_metadata_is_rejected_before_probe() {
    let path = flac("large-metadata");
    let bytes = fs::read(&path).unwrap();
    let mut expanded = bytes[..42].to_vec();
    expanded.extend([2, 0x10, 0, 1]);
    expanded.resize(expanded.len() + 1048577, 0);
    expanded.extend(&bytes[42..]);
    fs::write(&path, expanded).unwrap();
    assert_eq!(
        LocalFile::open(&path, Epochs::default())
            .err()
            .expect("metadata budget must apply before library allocations")
            .code,
        ErrorCode::ResourceBudgetExceeded
    );
}

const RIFF_PACKET: usize = 1152;

fn marker_wave(name: &str, frames: usize, runs: &[std::ops::Range<usize>]) -> (PathBuf, Vec<i32>) {
    let path = wave(name, 24, 2, frames);
    let mut bytes = fs::read(&path).unwrap();
    let mut expected = Vec::new();
    let (words, remainder) = bytes[44..].as_chunks_mut::<3>();
    assert!(remainder.is_empty());
    for (i, word) in words.iter_mut().enumerate() {
        let frame = i / 2;
        let marker = runs.iter().any(|r| r.contains(&frame));
        let high = if marker && frame.is_multiple_of(2) {
            5
        } else if marker {
            0xfa
        } else {
            0
        };
        word.copy_from_slice(&[i as u8, (i >> 8) as u8, high]);
        expected.push(i32::from_le_bytes([
            word[0],
            word[1],
            high,
            if high == 0xfa { 255 } else { 0 },
        ]));
    }
    fs::write(&path, bytes).unwrap();
    (path, expected)
}

fn marker_flac(wav: &std::path::Path) -> Vec<u8> {
    let path = wav.with_extension("flac");
    let encoded = std::process::Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-y", "-i"])
        .arg(wav)
        .args(["-c:a", "flac", "-frame_size", "1152"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        encoded.status.success(),
        "{}",
        String::from_utf8_lossy(&encoded.stderr)
    );
    fs::read(path).unwrap()
}

#[test]
fn split_dop_is_refused_before_either_reader_publishes_a_marker() {
    use earph_media::StreamingFlac;
    let start = RIFF_PACKET - 8;
    let (path, _) = marker_wave(
        "crossing.wav",
        RIFF_PACKET * 2,
        std::slice::from_ref(&(start..start + 16)),
    );
    let mut local = LocalFile::open(&path, Epochs::default()).unwrap();
    let first = local.next_block().unwrap().unwrap();
    assert_eq!(first.header().frame_count, start as u64);
    assert_eq!(
        local.next_block().unwrap_err().code,
        ErrorCode::FidelityPolicyConflict
    );

    let mut stream = StreamingFlac::open(std::io::Cursor::new(marker_flac(&path))).unwrap();
    assert_eq!(
        stream.next_frame().unwrap().unwrap().frame_count(),
        start as u64
    );
    assert_eq!(
        stream.next_frame().unwrap_err().code,
        ErrorCode::FidelityPolicyConflict
    );
}

#[test]
fn unconfirmed_packet_and_eof_markers_preserve_all_samples_and_positions() {
    use earph_core::audio::PcmSamples;
    use earph_media::StreamingFlac;
    let frames = RIFF_PACKET + 31;
    let (path, expected) = marker_wave(
        "short-runs.wav",
        frames,
        &[RIFF_PACKET - 8..RIFF_PACKET + 7, frames - 15..frames],
    );
    let mut local = LocalFile::open(&path, Epochs::default()).unwrap();
    let mut seen = 0;
    let mut sequence = 0;
    while let Some(block) = local.next_block().unwrap() {
        let header = block.header();
        assert_eq!(
            (header.sequence, header.frame_position),
            (sequence, seen as u64)
        );
        for n in 0..header.frame_count as usize * 2 {
            assert_eq!(
                block.integer_sample(n),
                Some(i64::from(expected[2 * seen + n]))
            );
        }
        seen += header.frame_count as usize;
        sequence += 1;
    }
    assert_eq!(seen, frames);
    let bytes = marker_flac(&path);
    let mut stream = StreamingFlac::open(std::io::Cursor::new(bytes.clone())).unwrap();
    let mut seen = 0;
    let mut sequence = 0;
    while let Some(frame) = stream.next_frame().unwrap() {
        assert_eq!(
            (frame.sequence(), frame.frame_position()),
            (sequence, seen as u64)
        );
        let count = frame.frame_count() as usize;
        let PcmSamples::Signed24(samples) = frame.into_samples() else {
            panic!("signed24")
        };
        assert_eq!(samples, expected[2 * seen..2 * (seen + count)]);
        seen += count;
        sequence += 1;
    }
    assert_eq!(seen, frames);

    // A wrong STREAMINFO MD5 is discovered only when the decoder verifies EOF.
    let mut damaged = bytes;
    damaged[26] ^= 1;
    let mut stream = StreamingFlac::open(std::io::Cursor::new(damaged)).unwrap();
    let mut released = 0;
    loop {
        match stream.next_frame() {
            Ok(Some(frame)) => {
                assert_eq!(frame.frame_position(), released);
                released += frame.frame_count();
            }
            Ok(None) => panic!("invalid checksum reached EOF"),
            Err(error) => {
                assert_eq!(released, (frames - 15) as u64);
                assert_eq!(stream.next_frame().unwrap_err(), error);
                break;
            }
        }
    }
}

#[test]
fn seek_discards_pending_markers_and_checks_the_run_at_the_target() {
    let boundary = 2 * RIFF_PACKET;
    let (path, expected) = marker_wave(
        "seek-run.wav",
        boundary + 37,
        &[RIFF_PACKET - 6..RIFF_PACKET, boundary - 8..boundary + 8],
    );
    for target in [boundary, boundary + 7, boundary + 8, boundary + 11] {
        let mut local = LocalFile::open(&path, Epochs::default()).unwrap();
        local
            .seek(
                target as u64,
                Epochs {
                    session: 2,
                    stream: 7,
                },
            )
            .unwrap();
        if target < boundary + 8 {
            assert_eq!(
                local.next_block().unwrap_err().code,
                ErrorCode::FidelityPolicyConflict
            );
        } else {
            let block = local.next_block().unwrap().unwrap();
            let header = block.header();
            assert_eq!(
                (header.frame_position, header.sequence, header.epochs.stream),
                (target as u64, 0, 7)
            );
            assert_eq!(
                block.integer_sample(0),
                Some(i64::from(expected[2 * target]))
            );
        }
    }
}

#[test]
fn an_entire_short_marker_file_is_released_once_after_verified_eof() {
    let (wav, expected) = marker_wave("short-only.wav", 15, std::slice::from_ref(&(0..15)));
    let mut local = LocalFile::open(&wav, Epochs::default()).unwrap();
    let block = local.next_block().unwrap().unwrap();
    assert_eq!(block.header().frame_count, 15);
    for (index, sample) in expected.iter().enumerate() {
        assert_eq!(block.integer_sample(index), Some(i64::from(*sample)));
    }
    assert!(local.next_block().unwrap().is_none());
    let mut stream =
        earph_media::StreamingFlac::open(std::io::Cursor::new(marker_flac(&wav))).unwrap();
    let block = stream.next_frame().unwrap().unwrap();
    assert_eq!(block.frame_count(), 15);
    assert_eq!(
        block.into_samples(),
        earph_core::audio::PcmSamples::Signed24(expected)
    );
    assert!(stream.next_frame().unwrap().is_none());
}

#[test]
fn one_flac_packet_can_publish_two_blocks_without_counting_eof_as_a_packet() {
    let (path, _) = marker_wave("single-packet.wav", 32, std::slice::from_ref(&(24..32)));
    let mut decoder =
        earph_media::StreamingFlac::open(std::io::Cursor::new(marker_flac(&path))).unwrap();
    assert_eq!(decoder.decoded_packets(), 0);
    for frames in [24, 8] {
        assert_eq!(decoder.next_frame().unwrap().unwrap().frame_count(), frames);
        assert_eq!(decoder.decoded_packets(), 1);
    }
    assert!(decoder.next_frame().unwrap().is_none());
    assert_eq!(decoder.decoded_packets(), 1);
}

#[test]
fn track_labels_follow_the_admitted_lossless_file_without_changing_samples() {
    let source = wave("track-label-source.wav", 16, 2, 257);
    let cases = [
        (source.clone(), false),
        (source.with_file_name("named.wav"), true),
        (source.with_extension("flac"), true),
        (source.with_extension("aiff"), true),
    ];
    for (path, tagged) in cases {
        if tagged {
            let mut command = std::process::Command::new("ffmpeg");
            command
                .args(["-nostdin", "-v", "error", "-y", "-i"])
                .arg(&source);
            command.args([
                "-metadata",
                "title=  First Light  ",
                "-metadata",
                "artist=Zöe",
            ]);
            if path.extension().unwrap() == "aiff" {
                command.args(["-write_id3v2", "1"]);
            }
            let encode = command.arg(&path).output().unwrap();
            assert!(
                encode.status.success(),
                "{}",
                String::from_utf8_lossy(&encode.stderr)
            );
        }
        let mut file = LocalFile::open(&path, Epochs::default()).unwrap();
        assert_eq!(
            file.track_labels().title.as_deref(),
            tagged.then_some("First Light"),
            "{path:?}"
        );
        assert_eq!(
            file.track_labels().artist.as_deref(),
            tagged.then_some("Zöe"),
            "{path:?}"
        );
        let mut index = 0;
        while let Some(block) = file.next_block().unwrap() {
            for i in 0..block.header().frame_count as usize * 2 {
                assert_eq!(block.integer_sample(i), Some(i64::from(sample(index, 16))));
                index += 1;
            }
        }
        assert_eq!(index, 514);
    }
}

#[test]
fn wave_info_after_audio_labels_the_track_and_incomplete_optional_tags_do_not_block_playback() {
    for incomplete in [false, true] {
        let path = wave(&format!("trailing-{incomplete}.wav"), 16, 2, 8199);
        let mut bytes = fs::read(&path).unwrap();
        let mut tags = b"INFO".to_vec();
        for (id, value) in [
            (b"INAM", " "),
            (b"IART", "\u{2066}"),
            (b"INAM", "After the song"),
            (b"IART", "Júlia"),
            (b"INAM", "Alternate title"),
            (b"IART", "Other artist"),
        ] {
            tags.extend(id);
            tags.extend((value.len() as u32).to_le_bytes());
            tags.extend(value.as_bytes());
            if value.len() % 2 == 1 {
                tags.push(0);
            }
        }
        bytes.extend(b"LIST");
        bytes.extend((tags.len() as u32).to_le_bytes());
        if incomplete {
            tags.truncate(6);
        }
        bytes.extend(tags);
        let riff_len = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&riff_len.to_le_bytes());
        fs::write(&path, bytes).unwrap();

        let mut file = LocalFile::open(&path, Epochs::default()).unwrap();
        let labels = file.track_labels();
        assert_eq!(
            labels.title.as_deref(),
            (!incomplete).then_some("After the song")
        );
        assert_eq!(labels.artist.as_deref(), (!incomplete).then_some("Júlia"));
        let mut index = 0;
        while let Some(block) = file.next_block().unwrap() {
            for i in 0..block.header().frame_count as usize * 2 {
                assert_eq!(block.integer_sample(i), Some(i64::from(sample(index, 16))));
                index += 1;
            }
        }
        assert_eq!(index, 8199 * 2);
    }
}

#[test]
fn flac_selects_the_first_usable_title_and_artist_independently() {
    let wav = wave("repeated-labels.wav", 16, 2, 257);
    let mut flac = marker_flac(&wav);
    // Replace the encoder's Vorbis comment block. Encoders can collapse repeated keys.
    let fields = [
        "TITLE=   ",
        "ARTIST=\u{202e}",
        "ARTIST=Ella",
        "TITLE=First light",
        "TITLE=Alternate",
        "ARTIST=Other artist",
    ];
    let mut comments = Vec::from(0u32.to_le_bytes()); // Empty vendor string.
    comments.extend((fields.len() as u32).to_le_bytes());
    for field in fields {
        comments.extend((field.len() as u32).to_le_bytes());
        comments.extend(field.as_bytes());
    }
    let mut offset = 4; // Skip the fLaC marker.
    loop {
        let last = flac[offset] & 0x80;
        let end = offset
            + 4
            + u32::from_be_bytes([0, flac[offset + 1], flac[offset + 2], flac[offset + 3]])
                as usize;
        if flac[offset] & 0x7f == 4 {
            let len = (comments.len() as u32).to_be_bytes();
            flac[offset + 1..offset + 4].copy_from_slice(&len[1..]);
            flac.splice(offset + 4..end, comments);
            break;
        }
        assert_eq!(last, 0, "encoder omitted the Vorbis comment block");
        offset = end;
    }
    let path = wav.with_extension("flac");
    fs::write(&path, flac).unwrap();
    let mut file = LocalFile::open(&path, Epochs::default()).unwrap();
    assert_eq!(
        file.track_labels(),
        &earph_media::LocalTrackLabels::new(Some("First light"), Some("Ella"))
    );
    let mut index = 0;
    while let Some(block) = file.next_block().unwrap() {
        for i in 0..block.header().frame_count as usize * 2 {
            assert_eq!(block.integer_sample(i), Some(i64::from(sample(index, 16))));
            index += 1;
        }
    }
    assert_eq!(index, 514);
}

#[test]
fn local_cover_reads_the_embedded_pixels_without_changing_audio() {
    let with_cover = include_bytes!("fixtures/front-cover.flac");
    let mut next = 4;
    let picture = loop {
        let header = &with_cover[next..next + 4];
        if header[0] & 127 == 6 {
            break next;
        }
        assert_eq!(header[0] & 128, 0);
        next += 4 + u32::from_be_bytes([0, header[1], header[2], header[3]]) as usize;
    };
    let mut absent = with_cover.to_vec();
    absent[picture] = (absent[picture] & 128) | 1; // A FLAC padding block.
    let mut unreadable = with_cover.to_vec();
    let png = unreadable
        .windows(8)
        .position(|bytes| bytes == b"\x89PNG\r\n\x1a\n")
        .unwrap();
    unreadable[png] = 0;
    let mut reference = None;
    for (name, bytes, expected_cover) in [
        ("album.flac", with_cover.as_slice(), true),
        ("absent.flac", absent.as_slice(), false),
        ("invalid-image.flac", unreadable.as_slice(), false),
    ] {
        let path = directory().join(name);
        fs::write(&path, bytes).unwrap();
        let mut file = LocalFile::open(&path, Epochs::default()).unwrap();
        let cover = file.take_cover();
        assert_eq!(cover.is_some(), expected_cover, "{name}");
        if let Some(cover) = cover {
            assert_eq!((cover.width, cover.height), (96, 96));
            let pixels = cover.pixels().unwrap();
            for ((x, y), color) in [
                ((1, 1), [22, 34, 50, 255]),
                ((64, 1), [97, 189, 177, 255]),
                ((1, 64), [247, 141, 117, 255]),
                ((64, 64), [233, 226, 187, 255]),
            ] {
                let n = (y * 96 + x) * 4;
                assert_eq!(&pixels[n..n + 4], &color);
            }
        }
        let mut audio = Vec::new();
        while let Some(block) = file.next_block().unwrap() {
            let count = block.header().frame_count as usize * 2;
            audio.extend((0..count).map(|i| block.integer_sample(i).unwrap()));
        }
        assert_eq!(audio.len(), 4097 * 2);
        if let Some(first) = &reference {
            assert_eq!(&audio, first);
        } else {
            reference = Some(audio);
        }
    }
}

#[test]
fn ordinary_large_jpeg_cover_is_resized_and_preserves_all_samples() {
    let original = include_bytes!("fixtures/front-cover.flac");
    let jpeg = include_bytes!("fixtures/front-cover-800.jpg");
    let mut start = 4;
    while original[start] & 127 != 6 {
        let size = u32::from_be_bytes([
            0,
            original[start + 1],
            original[start + 2],
            original[start + 3],
        ]);
        start += 4 + size as usize;
    }
    let old_size = u32::from_be_bytes([
        0,
        original[start + 1],
        original[start + 2],
        original[start + 3],
    ]) as usize;
    let mut picture = Vec::new();
    for part in [
        3u32.to_be_bytes().as_slice(),
        &10u32.to_be_bytes(),
        b"image/jpeg",
        &0u32.to_be_bytes(),
        &800u32.to_be_bytes(),
        &800u32.to_be_bytes(),
        &24u32.to_be_bytes(),
        &0u32.to_be_bytes(),
        &(jpeg.len() as u32).to_be_bytes(),
        jpeg,
    ] {
        picture.extend_from_slice(part);
    }
    let mut track = original[..start + 1].to_vec();
    track.extend_from_slice(&(picture.len() as u32).to_be_bytes()[1..]);
    track.extend_from_slice(&picture);
    track.extend_from_slice(&original[start + 4 + old_size..]);
    let path = directory().join("jpeg.flac");
    fs::write(&path, track).unwrap();
    let mut file = LocalFile::open(&path, Epochs::default()).unwrap();
    let cover = file.take_cover().expect("800 px front cover");
    assert_eq!((cover.width, cover.height), (96, 96));
    let pixels = cover.pixels().unwrap();
    let offset = (48 * 96 + 64) * 4;
    assert!(
        pixels[offset..offset + 3]
            .iter()
            .zip([233, 226, 187])
            .all(|(a, b)| a.abs_diff(b) <= 4)
    );
    let source = directory().join("original.flac");
    fs::write(&source, original).unwrap();
    let mut reference = LocalFile::open(&source, Epochs::default()).unwrap();
    let mut frames = 0;
    while let Some(block) = file.next_block().unwrap() {
        let prior = reference.next_block().unwrap().unwrap();
        assert_eq!(block.header().frame_count, prior.header().frame_count);
        for i in 0..block.header().frame_count as usize * 2 {
            assert_eq!(block.integer_sample(i), prior.integer_sample(i));
        }
        frames += block.header().frame_count;
    }
    assert!(reference.next_block().unwrap().is_none());
    assert_eq!(frames, 4097);
}
