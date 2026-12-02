// ABOUTME: Builds a FLAC track containing a large JPEG cover for playback tests.
// ABOUTME: Replaces the fixture picture block and preserves the original audio frames.

pub fn flac_with_large_cover() -> Vec<u8> {
    let original = include_bytes!("../fixtures/front-cover.flac");
    let jpeg = include_bytes!("../fixtures/front-cover-800.jpg");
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
    track
}
