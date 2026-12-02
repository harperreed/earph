// ABOUTME: Exercises negotiated in-band album covers, from multipart transfers to displayed pixels.
// ABOUTME: Checks scheduling, stream lifetime, malformed records and bounded discard behavior.
use base64::{Engine, engine::general_purpose::STANDARD};
use earph_network::sendspin::artwork::{ArtworkReceiver, channel_state};
use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};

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

#[test]
fn only_complete_album_art_and_scheduled_clears_change_the_display() {
    let data = include_bytes!("fixtures/sendspin-album-256.png");
    let mut rx = ArtworkReceiver::default();
    assert!(rx.receive(8, &announce(1000, data.len())).is_err());
    assert_eq!(channel_state()["channels"][0]["width"], 256);
    rx.start(&channel_state()).unwrap();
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
    rx.start(&channel_state()).unwrap();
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
