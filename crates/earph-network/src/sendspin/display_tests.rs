// ABOUTME: Exercises scheduled covers through the transport's asynchronous image worker.
// ABOUTME: Holds real PNG work across replacements, withdrawal and authenticated PCM delivery.
use super::*;
use earph_sendspin::message::ReceiveStamp;
use std::time::{Duration, Instant};

const PNG: &[u8] = include_bytes!("../../tests/fixtures/sendspin-album-256.png");
const TIMEOUT: Duration = Duration::from_secs(5);

impl Receiver {
    pub(in crate::sendspin::worker) fn gated() -> (Self, mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (started, starts) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let decoder = Decoder::start(move |bytes| {
            started.send(()).unwrap();
            gate.recv_timeout(TIMEOUT).unwrap();
            artwork::decode(bytes)
        })
        .unwrap();
        (
            Self {
                decoder: Some(decoder),
                ..Self::default()
            },
            starts,
            release,
        )
    }
}

fn record(id: u8, body: Vec<u8>) -> Complete {
    Complete {
        id,
        body,
        arrival: ReceiveStamp::new(0).unwrap(),
    }
}

fn start(display: &mut Receiver) {
    display.activate(false, true);
    let config =
        serde_json::json!({"type":"stream/start","payload":{"artwork":artwork::channel_state()}});
    display
        .receive(&record(0, serde_json::to_vec(&config).unwrap()), None)
        .unwrap();
}

fn announce(at: i64, size: usize) -> Complete {
    record(
        8,
        [&[2][..], &at.to_be_bytes(), &(size as u32).to_be_bytes()].concat(),
    )
}

fn image(display: &mut Receiver, at: i64, bytes: &[u8]) {
    display.receive(&announce(at, bytes.len()), None).unwrap();
    display
        .receive(&record(8, [&[0][..], bytes].concat()), None)
        .unwrap();
}

fn until(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !condition() {
        assert!(Instant::now() < deadline, "artwork worker did not progress");
        thread::yield_now();
    }
}

#[test]
fn album_pixels_are_processed_outside_the_socket_reader() {
    let mut display = Receiver::default();
    start(&mut display);
    display.receive(&announce(100, PNG.len()), None).unwrap();
    let pixels = record(8, [&[0][..], PNG].concat());
    let (_, peak, _, overflow) = crate::upnp::trace_allocations(|| {
        display.receive(&pixels, Some(99)).unwrap();
        assert!(display.tick(Some(99)).cover.is_none());
    });
    assert!(
        !overflow && peak < 96 * 96 * 4,
        "socket reader allocated {peak} bytes for an already assembled cover"
    );
    until(|| display.tick(Some(100)).cover.is_some());
}

#[test]
fn a_lost_decoder_clears_one_image_and_the_next_image_recovers() {
    let mut display = Receiver::default();
    start(&mut display);
    image(&mut display, 10, PNG);
    until(|| display.tick(Some(10)).cover.is_some());

    let (requests, jobs) = mpsc::sync_channel(1);
    let (completed, results) = mpsc::sync_channel(1);
    let thread = thread::spawn(move || {
        jobs.recv().unwrap();
        drop(completed);
    });
    display.decoder = Some(Decoder {
        requests: Some(requests),
        results,
        thread: Some(thread),
        busy: false,
    });
    image(&mut display, 20, PNG);
    until(|| {
        assert!(display.tick(Some(19)).cover.is_some());
        display.decoder.is_none()
    });
    assert!(display.tick(Some(20)).cover.is_none());
    assert!(display.decoder.is_none());
    image(&mut display, 30, PNG);
    until(|| display.tick(Some(30)).cover.is_some());
}

#[test]
fn abort_during_decode_prevents_publication() {
    let (mut display, starts, release) = Receiver::gated();
    start(&mut display);
    image(&mut display, 10, PNG);
    display.tick(Some(9));
    starts.recv_timeout(TIMEOUT).unwrap();

    display.receive(&record(8, vec![1]), Some(9)).unwrap();
    release.send(()).unwrap();
    until(|| {
        assert!(display.tick(Some(10)).cover.is_none());
        !display.decoder.as_ref().unwrap().busy
    });
}

#[test]
fn superseded_work_cannot_replace_a_clear_or_a_new_artwork_role() {
    let (mut display, starts, release) = Receiver::gated();
    for withdraw in [false, true] {
        start(&mut display);
        image(&mut display, 10, PNG);
        display.tick(Some(10));
        starts.recv_timeout(TIMEOUT).unwrap();
        image(&mut display, 20, PNG);
        if withdraw {
            display.activate(false, false);
            start(&mut display);
        } else {
            display.receive(&announce(30, 0), None).unwrap();
        }
        release.send(()).unwrap();
        until(|| {
            assert!(display.tick(Some(100)).cover.is_none());
            !display.decoder.as_ref().unwrap().busy
        });
        assert_eq!(starts.try_recv(), Err(mpsc::TryRecvError::Empty));
    }
    drop(display);
    assert_eq!(starts.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}

#[test]
fn the_next_album_survives_an_older_decode_and_waits_for_its_own_timestamp() {
    use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};
    let mut green = Vec::new();
    PngEncoder::new(&mut green)
        .write_image(
            &[0, 255, 0].repeat(256 * 256),
            256,
            256,
            ExtendedColorType::Rgb8,
        )
        .unwrap();
    let (mut display, starts, release) = Receiver::gated();
    start(&mut display);
    image(&mut display, 10, PNG);
    display.tick(Some(10));
    starts.recv_timeout(TIMEOUT).unwrap();
    image(&mut display, 20, &green);
    release.send(()).unwrap();
    until(|| {
        assert!(display.tick(Some(19)).cover.is_none());
        starts.try_recv().is_ok()
    });
    release.send(()).unwrap();
    until(|| {
        assert!(display.tick(Some(19)).cover.is_none());
        !display.decoder.as_ref().unwrap().busy
    });
    let cover = display.tick(Some(20)).cover.unwrap();
    assert_eq!(cover.pixels().unwrap(), [0, 255, 0, 255].repeat(96 * 96));
}
