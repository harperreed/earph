// ABOUTME: Exercises negotiated in-band album covers, from multipart transfers to displayed pixels.
// ABOUTME: Checks scheduling, stream lifetime, malformed records and bounded discard behavior.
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
fn complete_scheduled_album_art_survives_the_matching_metadata_transition() {
    let data = include_bytes!("fixtures/sendspin-album-96.png");
    let mut rx = ArtworkReceiver::default();
    assert!(rx.receive(8, &announce(1000, data.len())).is_err());
    rx.start(&channel_state()).unwrap();
    rx.receive(8, &announce(1000, data.len())).unwrap();
    rx.receive(8, &part(&data[..11])).unwrap();
    rx.advance(1200);
    assert!(rx.current().is_none());
    rx.track_changed(1000);
    rx.receive(8, &part(&data[11..])).unwrap();
    rx.advance(999);
    assert!(rx.current().is_none());
    rx.advance(1000);
    assert_eq!(
        rx.current().unwrap().pixels().unwrap(),
        [35, 55, 88, 255].repeat(96 * 96)
    );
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
    let data = png(96);
    let mut rx = ArtworkReceiver::default();
    assert!(rx.start(&serde_json::json!({"channels":[{"source":"artist","format":"png","width":96,"height":96}]})).is_err());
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
    for invalid in [png(95), data[..11].to_vec(), vec![7; 300_000]] {
        rx.receive(8, &announce(20, invalid.len())).unwrap();
        for bytes in invalid.chunks(32_768) {
            rx.receive(8, &part(bytes)).unwrap();
        }
        rx.advance(20);
        assert!(rx.current().is_none());
    }
    rx.receive(8, &announce(30, data.len())).unwrap();
    rx.track_changed(40);
    rx.receive(8, &part(&data)).unwrap();
    rx.advance(50);
    assert!(rx.current().is_none());
    rx.receive(8, &announce(60, data.len())).unwrap();
    rx.receive(8, &part(&data)).unwrap();
    rx.advance(60);
    assert!(rx.current().is_some());
    rx.track_changed(61);
    assert!(rx.current().is_none());
    rx.end().unwrap();
}
