// ABOUTME: Exercises negotiated in-band album covers, from multipart transfers to displayed pixels.
// ABOUTME: Checks scheduling, stream lifetime, malformed records and bounded discard behavior.
use base64::{Engine, engine::general_purpose::STANDARD};
use earph_network::sendspin::artwork::{ArtworkReceiver, channel_state};
use image::{
    ExtendedColorType, ImageEncoder,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};

fn png(side: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    let pixels = [35, 55, 88, 255].repeat((side * side) as usize);
    PngEncoder::new(&mut bytes)
        .write_image(&pixels, side, side, ExtendedColorType::Rgba8)
        .unwrap();
    bytes
}

fn announce(time: i64, size: usize) -> Vec<u8> {
    let mut message = vec![2];
    message.extend(time.to_be_bytes());
    message.extend((size as u32).to_be_bytes());
    message
}

fn part(data: &[u8]) -> Vec<u8> {
    let mut body = vec![0];
    body.extend_from_slice(data);
    body
}

fn album(side: u32) -> serde_json::Value {
    serde_json::json!({"channels":[{"source":"album","format":"png","width":side,"height":side}]})
}

fn show(rx: &mut ArtworkReceiver, data: &[u8]) {
    rx.receive(8, &announce(100, data.len())).unwrap();
    for bytes in data.chunks(32_768) {
        rx.receive(8, &part(bytes)).unwrap();
    }
    rx.advance(100);
}

#[test]
fn the_requested_cover_reaches_the_display_at_full_size() {
    let mut rx = ArtworkReceiver::default();
    let requested = channel_state();
    assert_eq!(requested, album(256));
    rx.start(&requested).unwrap();
    show(&mut rx, &png(256));
    let cover = rx.current().unwrap();
    let detail = STANDARD.decode(cover.detail_png.as_ref().unwrap()).unwrap();
    assert!(detail.len() <= 256 * 1024);
    let pixels = image::load_from_memory(&detail).unwrap().into_rgba8();
    assert_eq!(pixels.dimensions(), (256, 256));
    assert_eq!(pixels.get_pixel(255, 255).0, [35, 55, 88, 255]);
    assert_eq!((cover.width, cover.height), (96, 96));
}

#[test]
fn dense_rgba_art_fits_the_transfer_and_retains_a_bounded_detail_image() {
    // A noisy RGBA image leaves little room for compression on either side of the transfer.
    let mut seed = 1_u32;
    let data: Vec<u8> = (0..256 * 256 * 4)
        .map(|i| {
            if i % 4 == 3 {
                return 255;
            }
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 24) as u8
        })
        .collect();
    let mut encoded = Vec::new();
    PngEncoder::new_with_quality(&mut encoded, CompressionType::Best, FilterType::NoFilter)
        .write_image(&data, 256, 256, ExtendedColorType::Rgba8)
        .unwrap();
    assert!(encoded.len() <= 256 * 1024);
    let mut rx = ArtworkReceiver::default();
    rx.start(&channel_state()).unwrap();
    show(&mut rx, &encoded);
    let cover = rx.current().unwrap();
    let detail = STANDARD.decode(cover.detail_png.as_ref().unwrap()).unwrap();
    assert!(detail.len() <= 256 * 1024);
    let pixels = image::load_from_memory(&detail).unwrap().into_rgba8();
    assert_eq!(pixels.dimensions(), (208, 208));
}

#[test]
fn the_decoded_frame_limit_still_accepts_256_pixel_rgba16() {
    let mut rx = ArtworkReceiver::default();
    let side = 256;
    let mut encoded = Vec::new();
    PngEncoder::new(&mut encoded)
        .write_image(
            &vec![0xff; side * side * 8],
            side as u32,
            side as u32,
            ExtendedColorType::Rgba16,
        )
        .unwrap();
    assert!(encoded.len() <= 256 * 1024);
    rx.start(&album(side as u32)).unwrap();
    show(&mut rx, &encoded);
    assert!(rx.current().is_some());
}

#[test]
fn a_smaller_announced_size_must_match_the_png_pixels() {
    let mut rx = ArtworkReceiver::default();
    for side in [0, 257, u32::MAX] {
        assert!(rx.start(&album(side)).is_err());
    }
    let mut rectangular = album(256);
    rectangular["channels"][0]["height"] = 255.into();
    assert!(rx.start(&rectangular).is_err());
    rx.start(&album(64)).unwrap();
    show(&mut rx, &png(64));
    let cover = rx.current().unwrap();
    assert_eq!((cover.width, cover.height), (64, 64));
    assert!(cover.detail_png.is_none());
    show(&mut rx, &png(256));
    assert!(rx.current().is_none());
}

#[test]
fn a_size_change_requires_cancellation_and_discards_a_pending_cover() {
    let mut rx = ArtworkReceiver::default();
    let data = png(128);
    rx.start(&album(128)).unwrap();
    rx.receive(8, &announce(100, data.len())).unwrap();
    assert!(rx.start(&channel_state()).is_err());
    rx.receive(8, &part(&data)).unwrap();
    rx.start(&channel_state()).unwrap();
    rx.advance(100);
    assert!(rx.current().is_none());
}

#[test]
fn only_complete_album_art_and_scheduled_clears_change_the_display() {
    let data = include_bytes!("fixtures/sendspin-album-256.png");
    let mut rx = ArtworkReceiver::default();
    assert!(rx.receive(8, &announce(1000, data.len())).is_err());
    rx.start(&album(256)).unwrap();
    rx.receive(8, &announce(1000, data.len())).unwrap();
    rx.receive(8, &part(&data[..11])).unwrap();
    rx.advance(1200);
    assert!(rx.current().is_none());
    rx.receive(8, &part(&data[11..])).unwrap();
    rx.advance(999);
    assert!(rx.current().is_none());
    rx.advance(1000);
    let cover = rx.current().unwrap();
    assert_eq!((cover.width, cover.height), (96, 96));
    // Each thumbnail pixel averages neighboring dark and light stripes.
    for pixel in cover.pixels().unwrap().as_chunks::<4>().0 {
        assert!((36..235).contains(&pixel[0]));
    }
    let detail = &serde_json::to_value(cover.as_ref()).unwrap()["detail_png"];
    let png = STANDARD.decode(detail.as_str().unwrap()).unwrap();
    assert!(!png.windows(11).any(|window| window == b"camera note"));
    let pixels = image::load_from_memory(&png).unwrap().into_rgba8();
    assert_eq!(pixels.dimensions(), (256, 256));
    assert_eq!(pixels.get_pixel(120, 100).0, [35, 55, 88, 255]);
    assert_eq!(pixels.get_pixel(121, 100).0, [235, 225, 208, 255]);
    rx.receive(8, &announce(1500, 0)).unwrap();
    rx.receive(8, &[1]).unwrap();
    rx.advance(1600);
    assert!(rx.current().is_some());
    rx.receive(8, &announce(1800, 0)).unwrap();
    rx.advance(1799);
    assert!(rx.current().is_some());
    rx.advance(1800);
    assert!(rx.current().is_none());
    rx.end().unwrap();
    assert!(rx.receive(8, &announce(0, 0)).is_err());
}

#[test]
fn malformed_records_fail_and_unusable_images_leave_the_player_without_a_cover() {
    let data = png(256);
    let mut rx = ArtworkReceiver::default();
    assert!(rx.start(&serde_json::json!({"channels":[{"source":"artist","format":"png","width":256,"height":256}]})).is_err());
    rx.start(&album(256)).unwrap();
    for body in [&[][..], &[3], &[4], &[1, 0], &[2, 0], &[0]] {
        assert!(rx.receive(8, body).is_err());
    }
    assert!(rx.receive(9, &announce(1, 0)).is_err());
    rx.receive(8, &announce(10, data.len())).unwrap();
    assert!(rx.receive(8, &announce(10, 1)).is_err());
    assert!(rx.end().is_err());
    assert!(rx.receive(8, &part(&vec![0; 65518])).is_err());
    assert!(rx.receive(8, &part(&vec![0; data.len() + 1])).is_err());
    rx.receive(8, &[1]).unwrap();
    for invalid in [
        include_bytes!("fixtures/sendspin-album-96.png").to_vec(),
        data[..11].to_vec(),
        vec![7; 300_000],
    ] {
        rx.receive(8, &announce(20, invalid.len())).unwrap();
        for bytes in invalid.chunks(32_768) {
            rx.receive(8, &part(bytes)).unwrap();
        }
        rx.advance(20);
        assert!(rx.current().is_none());
    }
    rx.receive(8, &announce(60, data.len())).unwrap();
    rx.receive(8, &part(&data)).unwrap();
    rx.advance(60);
    assert!(rx.current().is_some());
    rx.end().unwrap();
    assert!(rx.current().is_none());
}
