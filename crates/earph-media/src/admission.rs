// ABOUTME: Admits regular local files with bounded container metadata.
// ABOUTME: Checks sizes before codec libraries allocate embedded tags or artwork.
use crate::{BUDGET, INVALID, LocalTrackLabels};
use earph_core::{EngineError, ErrorCode};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

const UNSUPPORTED_CONTAINER: EngineError = EngineError::new(
    ErrorCode::FormatUnsupported,
    "Earph couldn't read this file as WAV, FLAC or AIFF. Try a copy in one of those formats.",
);
const MAX_CHUNKS: usize = 256;
const MAX_METADATA_BYTES: u64 = 1024 * 1024;

pub fn open(path: &Path) -> Result<(File, LocalTrackLabels), EngineError> {
    let mut file = open_regular(path)?;
    let length = file.metadata().map_err(|_| INVALID)?.len();
    let wave_labels = admit(&mut file, length)?;
    Ok((file, wave_labels))
}

pub(crate) fn admit(
    source: &mut (impl Read + Seek),
    length: u64,
) -> Result<LocalTrackLabels, EngineError> {
    let mut labels = LocalTrackLabels::default();
    preflight(source, length, &mut labels)?;
    source.rewind().map_err(|_| INVALID)?;
    Ok(labels)
}

/// Classifies only container magic. The selected reader must admit its own reopened file.
pub fn is_dsd(path: &Path) -> Result<bool, EngineError> {
    let mut file = open_regular(path)?;
    let mut magic = [0; 4];
    file.read_exact(&mut magic).map_err(|_| INVALID)?;
    Ok(matches!(&magic, b"DSD " | b"FRM8"))
}

pub(crate) fn open_regular(path: &Path) -> Result<File, EngineError> {
    if !std::fs::metadata(path).map_err(open_error)?.is_file() {
        return Err(INVALID);
    }
    let fd = rustix::fs::open(
        path,
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::NONBLOCK | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )
    .map_err(|error| open_error(error.into()))?;
    let file = File::from(fd);
    let metadata = file.metadata().map_err(|_| INVALID)?;
    if !metadata.is_file() {
        return Err(INVALID);
    }
    Ok(file)
}

fn open_error(error: std::io::Error) -> EngineError {
    if error.kind() == std::io::ErrorKind::NotFound {
        EngineError::new(
            INVALID.code,
            "File not found. Locate the file and add it to the queue again.",
        )
    } else {
        INVALID
    }
}

fn preflight(
    file: &mut (impl Read + Seek),
    file_len: u64,
    wave_labels: &mut LocalTrackLabels,
) -> Result<(), EngineError> {
    let mut magic = [0; 4];
    file.read_exact(&mut magic).map_err(|_| INVALID)?;
    if magic == *b"fLaC" {
        let mut position = 4_u64;
        for _ in 0..MAX_CHUNKS {
            let mut header = [0; 4];
            file.read_exact(&mut header).map_err(|_| INVALID)?;
            let size = u32::from_be_bytes([0, header[1], header[2], header[3]]) as u64;
            position = position.checked_add(4 + size).ok_or(BUDGET)?;
            if position > file_len {
                return Err(INVALID);
            }
            if position > MAX_METADATA_BYTES {
                return Err(BUDGET);
            }
            file.seek(SeekFrom::Start(position)).map_err(|_| INVALID)?;
            if header[0] & 128 != 0 {
                return Ok(());
            }
        }
        return Err(BUDGET);
    }
    let big_endian = match &magic {
        b"RIFF" => false,
        b"FORM" => true,
        _ => return Err(UNSUPPORTED_CONTAINER),
    };
    let mut form = [0; 8];
    file.read_exact(&mut form).map_err(|_| INVALID)?;
    if (!big_endian && &form[4..] != b"WAVE")
        || (big_endian && &form[4..] != b"AIFF" && &form[4..] != b"AIFC")
    {
        return Err(UNSUPPORTED_CONTAINER);
    }
    let length = if big_endian {
        u32::from_be_bytes(form[..4].try_into().map_err(|_| INVALID)?)
    } else {
        u32::from_le_bytes(form[..4].try_into().map_err(|_| INVALID)?)
    };
    let container_end = u64::from(length).checked_add(8).ok_or(INVALID)?;
    if container_end > file_len {
        return Err(INVALID);
    }
    let mut position = 12_u64;
    let mut info_fields_left = MAX_CHUNKS;
    for chunk in 0..MAX_CHUNKS {
        let mut header = [0; 8];
        file.read_exact(&mut header).map_err(|_| INVALID)?;
        let size = if big_endian {
            u32::from_be_bytes(header[4..].try_into().map_err(|_| INVALID)?)
        } else {
            u32::from_le_bytes(header[4..].try_into().map_err(|_| INVALID)?)
        } as u64;
        let end = position.checked_add(8 + size).ok_or(INVALID)?;
        if end > file_len || end > container_end {
            return Err(INVALID);
        }
        if !big_endian && &header[..4] == b"data" {
            // Audio is admitted. Only look for optional tags inside the remaining RIFF bounds.
            let _ = trailing_wave_labels(
                file,
                end + size % 2,
                container_end,
                MAX_CHUNKS - chunk - 1,
                MAX_METADATA_BYTES.saturating_sub(position + 8),
                &mut info_fields_left,
                wave_labels,
            );
            return Ok(());
        }
        if big_endian && &header[..4] == b"SSND" {
            return Ok(());
        }
        position = end.checked_add(size % 2).ok_or(INVALID)?;
        if position > MAX_METADATA_BYTES {
            return Err(BUDGET);
        }
        if !big_endian && &header[..4] == b"LIST" {
            // Optional display tags cannot change admission. Resume at the checked chunk boundary.
            let _ = crate::labels::wave_info(file, size, &mut info_fields_left, wave_labels);
        }
        file.seek(SeekFrom::Start(position)).map_err(|_| INVALID)?;
    }
    Err(BUDGET)
}

fn trailing_wave_labels(
    file: &mut (impl Read + Seek),
    mut position: u64,
    container_end: u64,
    chunks_left: usize,
    mut bytes_left: u64,
    info_fields_left: &mut usize,
    labels: &mut LocalTrackLabels,
) -> std::io::Result<()> {
    for _ in 0..chunks_left {
        if container_end.saturating_sub(position) < 8 || bytes_left < 8 || *info_fields_left == 0 {
            break;
        }
        file.seek(SeekFrom::Start(position))?;
        let mut header = [0; 8];
        file.read_exact(&mut header)?;
        let size = u64::from(u32::from_le_bytes(header[4..].try_into().unwrap()));
        position += 8 + size + size % 2;
        if position > container_end {
            break;
        }
        bytes_left -= 8;
        if &header[..4] == b"LIST" && size <= bytes_left {
            crate::labels::wave_info(file, size, info_fields_left, labels)?;
            bytes_left -= size;
        }
    }
    Ok(())
}
