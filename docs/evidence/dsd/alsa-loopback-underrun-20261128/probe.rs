// ABOUTME: Starves the real typed worker on a Linux kernel loopback inside the offline guest.
// ABOUTME: Checks the accepted DoP bytes, terminal source frontier, and explicit stream release.
#[test]
fn kernel_loopback_dop_underrun_preserves_the_accepted_prefix() {
    assert_eq!(
        fs::read_to_string("/sys/class/sound/card0/id")
            .unwrap()
            .trim(),
        "Loopback"
    );
    let directory = PathBuf::from("/tmp");
    let capture = directory.join("carrier.raw");
    let path = directory.join("source.dff");
    let source: Vec<_> = (0u32..32768).map(|i| (i % 251) as u8).collect();
    fs::write(&path, containers::dff(&source, 2_822_400)).unwrap();
    let (mut settings, entries, view) = fixture(&[path], "capture");
    let config = settings.snapshot.output.as_mut().unwrap();
    config.endpoint = "capture".to_owned();
    config.period_frames = 1024;
    config.buffer_frames = 4096;
    let id = entries[0].id.clone();
    let (events, _receive) = mpsc::sync_channel(64);
    let mut owner = dsd::DsdPlayback::prepare(
        settings,
        entries,
        Arc::default(),
        view,
        Arc::default(),
        &events,
    )
    .unwrap();
    owner.settings.snapshot.muted = false;
    let authority = dsd::SubmissionAuthority::SoftwareCapture;
    let deadline = Instant::now() + Duration::from_secs(2);
    let position = loop {
        assert!(Instant::now() < deadline);
        assert!(!owner.step_authorized(&events, &authority).unwrap());
        let obs = owner.observe().unwrap();
        if let Some(output) = obs.output {
            assert_eq!(obs.qualification, DsdQualification::Unverified);
            assert_eq!(
                output.submitted_carrier_frames * 16,
                obs.source_position_bits
            );
            break output.submitted_carrier_frames;
        }
    };
    assert!(position > 0);
    let pcm = "/proc/asound/card0/pcm0p/sub0";
    let params = fs::read_to_string(format!("{pcm}/hw_params")).unwrap();
    assert!(params.contains("format: S24_3LE"));
    assert!(params.contains("rate: 176400 "));
    assert!(params.contains("channels: 2"));
    let status = || fs::read_to_string(format!("{pcm}/status")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !status().contains("XRUN") {
        assert!(
            Instant::now() < deadline,
            "kernel did not report XRUN: {}",
            status()
        );
        thread::sleep(Duration::from_millis(5));
    }
    let fault = loop {
        assert!(Instant::now() < deadline);
        match owner.step_authorized(&events, &authority) {
            Err(error) => break error,
            Ok(finished) => assert!(!finished),
        }
    };
    assert_eq!(fault.code, ErrorCode::OutputFault);
    let mut active = Some(ActiveSource::Dsd(Box::new(owner)));
    let mut terminal = None;
    let mut retirement = DsdRetirement::default();
    action_failure(
        &mut active,
        &mut None,
        &mut terminal,
        None,
        fault,
        FailureContext {
            retirement: Some(&mut retirement),
            ..Default::default()
        },
        &events,
    );
    assert!(active.is_none() && retirement.failure.is_none());
    let terminal = terminal.unwrap();
    assert_eq!(terminal.token.final_entry_id, id);
    let SourceTerminalOutcome::Failed {
        error,
        observation: Some(LocalPlaybackObservation::Dsd(terminal)),
        ..
    } = terminal.outcome
    else {
        panic!("missing DSD error and source position");
    };
    assert_eq!(error, fault);
    assert!(terminal.output.is_none() && terminal.completion_basis.is_none());
    assert_eq!(terminal.qualification, DsdQualification::Unverified);
    let boundary = terminal.last_boundary.unwrap();
    assert_eq!(boundary.reason, DsdCloseReason::Failed);
    assert_eq!(boundary.source_entry_id, id);
    assert_eq!(boundary.source_position_bits, position * 16);
    assert_eq!(boundary.submitted_carrier_frames, position);
    assert!(status().contains("closed"));
    let bytes = fs::read(&capture).unwrap();
    assert_eq!(bytes.len() as u64, position * 6);
    let recovered = consume(&bytes);
    assert_eq!(recovered, source[..4 * position as usize]);
    println!(
        "DOP_RESULT {}",
        serde_json::json!({
            "kernel_state_before_failed_write":"XRUN","format":"S24_3LE","channels":2,
            "carrier_rate_hz":176400,"accepted_carrier_frames":position,"source_bits":position*16,
            "capture_bytes":bytes.len(),"capture_sha256":earph_core::profiles::ProfileObjectHash::digest(&bytes),
            "public_qualification":terminal.qualification,"error":fault.code,"kernel_handle_after_close":"closed"
        })
    );
}
