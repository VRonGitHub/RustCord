// Adapted from Serein (https://github.com/ViceVerse-cz/Serein) at commit a0e72cc,
// file `crates/discord-voice/src/test_stream.rs` and the stream tests of `transport.rs`.
// Copyright (c) 2026 Serein contributors. Licensed under MIT OR Apache-2.0; RustCord's
// modifications are under the same terms. See crates/voice/NOTICE.md.
//! Device-free Go Live sender/viewer integration; no Discord connection or capture device.
use super::*;
use crate::{
    crypto::Encryption,
    screen::{AudioChunk, EncodedFrame, Settings, SourceId, Video},
    test_mls::Delivery,
    video_receive::Output,
};
use futures_util::SinkExt;
use std::sync::{
    OnceLock,
    atomic::{AtomicU32, AtomicU64},
};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::WebSocketStream;

type TestSocket = WebSocketStream<TcpStream>;

async fn event(ws: &mut TestSocket, value: Value) {
    ws.send(Message::Text(value.to_string().into()))
        .await
        .unwrap();
}

async fn message(ws: &mut TestSocket) -> Message {
    loop {
        let message = ws.next().await.unwrap().unwrap();
        if let Message::Text(text) = &message {
            let value: Value = serde_json::from_str(text).unwrap();
            if value["op"] == 3 {
                event(ws, json!({"op":6,"d":{"t":value["d"]["t"]}})).await;
                continue;
            }
        }
        return message;
    }
}

async fn connect(
    listener: &TcpListener,
    delivery: &Delivery,
    user: u64,
) -> (TestSocket, UdpSocket, SocketAddr, Vec<u8>, bool) {
    let (tcp, _) = listener.accept().await.unwrap();
    let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
    let identify = message(&mut ws).await;
    let identify: Value = serde_json::from_str(identify.to_text().unwrap()).unwrap();
    assert_eq!(identify["op"], 0);
    assert_eq!(identify["d"]["user_id"], user.to_string());
    assert_eq!(identify["d"]["server_id"], "4");
    assert_eq!(identify["d"]["video"], true);
    assert_eq!(identify["d"]["max_dave_protocol_version"], 1);
    let udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    event(&mut ws, json!({"op":8,"d":{"heartbeat_interval":5000}})).await;
    event(&mut ws, json!({"op":2,"d":{"ssrc":40+user,"ip":"127.0.0.1","port":udp.local_addr().unwrap().port(),"modes":[MODE],"streams":[{"ssrc":50+user}]}})).await;
    let mut probe = [0; 74];
    let (length, client) = udp.recv_from(&mut probe).await.unwrap();
    assert_eq!(length, 74);
    probe[..4].copy_from_slice(&[0, 2, 0, 70]);
    probe[8..17].copy_from_slice(b"127.0.0.1");
    probe[72..].copy_from_slice(&client.port().to_be_bytes());
    udp.send_to(&probe, client).await.unwrap();
    let selected = message(&mut ws).await;
    let selected: Value = serde_json::from_str(selected.to_text().unwrap()).unwrap();
    assert_eq!(selected["op"], 1);
    assert_eq!(selected["d"]["codecs"][0]["payload_type"], 120);
    let codecs = selected["d"]["codecs"].as_array().unwrap();
    let h264 = codecs.iter().find(|codec| codec["name"] == "H264").unwrap();
    assert_eq!(h264["payload_type"], 101);
    assert_eq!(h264["rtx_payload_type"], 102);
    assert_eq!(h264["encode"], user == 1);
    assert_eq!(h264["decode"], user == 2);
    ws.send(Message::Binary(
        [&[0, 1, 25], delivery.external.as_slice()].concat().into(),
    ))
    .await
    .unwrap();
    event(&mut ws, json!({"op":11,"d":{"user_ids":["1","2"]}})).await;
    event(&mut ws, json!({"op":4,"d":{"mode":MODE,"secret_key":vec![7;32],"dave_protocol_version":1,"video_codec":"H264"}})).await;
    let mut soundshare = false;
    let package = loop {
        match message(&mut ws).await {
            Message::Binary(package) => break package.to_vec(),
            Message::Text(text) => {
                let value: Value = serde_json::from_str(&text).unwrap();
                assert_eq!(value["op"], 5);
                soundshare |= value["d"]["speaking"] == 2;
            }
            other => panic!("Unexpected negotiation frame: {other:?}"),
        }
    };
    assert_eq!(package[0], 26);
    (ws, udp, client, package, soundshare)
}

fn credentials(user: u64) -> StreamCredentials {
    StreamCredentials {
        user,
        server: 4,
        session: Zeroizing::new("synthetic-session".into()),
        token: Zeroizing::new("synthetic-token".into()),
        agreed_plain: false,
    }
}

#[test]
fn stream_dave_group_follows_the_rtc_server() {
    assert_eq!(dave_group(4), Ok(3));
    assert!(dave_group(0).is_err() && dave_group(1).is_err());
    let codecs = stream_codecs(true, false);
    assert_eq!(codecs.len(), 2);
    assert_eq!(codecs[1]["encode"], true);
    let names = |codecs: Vec<Value>| -> Vec<String> { codecs.iter().map(|codec| codec["name"].as_str().unwrap().into()).collect() };
    assert_eq!(names(codecs), ["opus", "H264"]);
    let watching = stream_codecs(false, true);
    assert_eq!((&watching[2]["encode"], &watching[2]["decode"]), (&json!(false), &json!(true)));
    assert_eq!(names(watching), ["opus", "H264", "VP8"]);
    // RustCord plays VP8, but never sends it.
    let available = |codec: &str| [false, true].map(|watching| codec_available(&json!({"video_codec":codec}), watching));
    assert_eq!(available("h264"), [true, true]);
    assert_eq!(available("VP8"), [false, true]);
    assert_eq!(available("H265"), [false, false]);
    assert!(!codec_available(&json!({}), true));
}

#[test]
fn stream_wants_follow_primary_sources_only() {
    let mut receivers = Receivers::default();
    receivers.announce(1, 51).unwrap();
    receivers.announce_rtx(51, 52).unwrap();
    receivers.announce(1, 53).unwrap();
    assert_eq!(stream_sink_wants(&receivers, None)["d"], json!({"any":100,"51":100,"53":100}));
    receivers.retain_user_sources(1, &[53]);
    assert_eq!(stream_sink_wants(&receivers, None)["d"], json!({"any":100,"53":100}));
    assert_eq!(
        stream_sink_wants(&receivers, Some(921_600))["d"],
        json!({"any":100,"53":100,"pixelCounts":{"53":921_600}})
    );
}

#[test]
fn a_video_follows_the_size_its_viewers_show_it_at() {
    let mut known = None;
    let mut wants = |data: Value| (viewers_want(&data, 51, &mut known), known);
    // Nothing is said about the size, or about another video's.
    assert_eq!(wants(json!({"any":100})), (false, None));
    assert_eq!(wants(json!({"any":100,"51":100,"pixelCounts":{"53":4}})), (false, None));
    assert_eq!(wants(json!({"any":100,"pixelCounts":{"51":57_600}})), (true, Some(57_600.0)));
    // (A window that is being resized doesn't change the quality all the time.)
    assert_eq!(wants(json!({"any":100,"pixelCounts":{"51":58_000}})), (false, Some(57_600.0)));
    assert_eq!(wants(json!({"any":100,"pixelCounts":{"51":921_600}})), (true, Some(921_600.0)));
    assert_eq!(wants(json!({"any":100,"pixelCounts":{"51":0}})), (true, None));
}

#[test]
fn the_shown_size_is_told_once_it_settled() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut shown = Shown::new(start);
    // Nothing is known at first, so nothing is said.
    assert!(!shown.changed(0, at(900)) && shown.pixels().is_none());
    // A window that is being resized waits until it rests.
    assert!((0..50).all(|step| !shown.changed(100_000 + step, at(1000 + 20 * u64::from(step)))));
    assert!(!shown.changed(100_049, at(2400)));
    assert!(shown.changed(100_049, at(2500)));
    assert_eq!(shown.pixels(), Some(100_049));
    // (Once.)
    assert!(!shown.changed(100_049, at(9000)));
    // A size seen for a moment changes nothing.
    assert!(!shown.changed(7, at(9100)) && !shown.changed(100_049, at(9120)) && !shown.changed(100_049, at(9900)));
}

/// The viewer's video for `seconds`, looked at 50 times a second as in `run_stream`:
/// `pictures` and `packets` come each second. Says when a keyframe was asked for and
/// whether the video counted as stalled at the end.
fn watched(
    watch: &mut VideoWatch,
    receivers: &mut Receivers,
    decoder: &DecoderQueue,
    now: &mut Instant,
    seconds: u32,
    pictures: u32,
    packets: u32,
) -> (Vec<u32>, bool) {
    let (mut asked, mut stalled) = (Vec::new(), false);
    for tick in 0..seconds * 50 {
        *now += Duration::from_millis(20);
        let come = |each_second: u32| (tick + 1) * each_second / 50 - tick * each_second / 50;
        (0..come(packets)).for_each(|_| watch.packet(*now));
        decoder.counters.pictures.fetch_add(come(pictures).into(), Ordering::Relaxed);
        stalled = watch.tick(receivers, decoder, *now);
        if !receivers.take_keyframe_requests(now.into_std()).is_empty() {
            asked.push(tick / 50);
        }
    }
    (asked, stalled)
}

#[test]
fn a_frozen_stream_comes_back_and_a_still_one_is_left_alone() {
    let (decoder, _lost) = spawn_decoder(crate::video_receive::Output::new(|| {})).unwrap();
    let mut receivers = Receivers::default();
    receivers.announce(7, 700).unwrap();
    assert!(receivers.accept(7, true));
    let mut now = Instant::now();
    let mut watch = VideoWatch::new(now);
    let mut run = |receivers: &mut Receivers, seconds, pictures, packets| {
        watched(&mut watch, receivers, &decoder, &mut now, seconds, pictures, packets)
    };
    assert_eq!(run(&mut receivers, 60, 30, 300), (vec![], false));
    // A still picture (phones send nothing for one): asked about less and less.
    let (asked, stalled) = run(&mut receivers, 120, 0, 0);
    assert!(!stalled && asked.len() <= 6 && asked[0] >= 2, "{asked:?}");
    // One keyframe answers each request: that is how it is with a still picture.
    assert_eq!(run(&mut receivers, 5, 30, 300), (vec![], false));
    // It moved again since: when nothing comes now, RustCord asks as soon as the first time.
    let (asked, stalled) = run(&mut receivers, 5, 0, 0);
    assert!(!stalled && asked.first().is_some_and(|second| (2..=3).contains(second)), "{asked:?}");
    assert_eq!(run(&mut receivers, 5, 30, 300), (vec![], false));
    // Packets that make no picture: something is wrong here, so RustCord asks within two
    // seconds and starts over after four, as opening the stream again would.
    let (asked, stalled) = run(&mut receivers, 3, 0, 300);
    assert!(stalled && asked[0] == 1, "{asked:?}");
    assert!(!receivers.awaiting());
    let (asked, stalled) = run(&mut receivers, 2, 0, 300);
    assert!(stalled && !asked.is_empty() && receivers.awaiting(), "{asked:?}");
    // Its keyframe ends that.
    assert!(receivers.accept(7, true));
    assert_eq!(run(&mut receivers, 10, 30, 300), (vec![], false));
}

#[test]
fn a_large_picture_may_take_its_time() {
    let (decoder, _lost) = spawn_decoder(crate::video_receive::Output::new(|| {})).unwrap();
    let mut receivers = Receivers::default();
    receivers.announce(7, 700).unwrap();
    assert!(receivers.accept(7, true) && !receivers.arriving());
    let mut now = Instant::now();
    let mut watch = VideoWatch::new(now);
    // The first part of a keyframe; the rest comes slowly, but all of it.
    assert!(receivers.push(700, 1, 90, false, &[0x7c, 0x85, 1]).is_none());
    assert!(receivers.arriving());
    let (asked, stalled) = watched(&mut watch, &mut receivers, &decoder, &mut now, 9, 0, 300);
    assert!(stalled && asked.is_empty() && !receivers.awaiting(), "{asked:?}");
    // Not forever.
    let (asked, _) = watched(&mut watch, &mut receivers, &decoder, &mut now, 3, 0, 300);
    assert!(!asked.is_empty() && receivers.awaiting(), "{asked:?}");
    // Nor when a part of it is missing.
    assert!(receivers.push(700, 9, 180, false, &[0x7c, 0x85, 1]).is_none());
    assert!(receivers.push(700, 11, 180, false, &[0x7c, 0x05, 1]).is_none());
    std::thread::sleep(Duration::from_millis(2));
    assert!(!receivers.arriving());
}

#[tokio::test]
async fn local_stream_sender_and_viewer_deliver_audio_and_video() {
    timeout(Duration::from_secs(20), exchange())
        .await
        .expect("Synthetic Go Live exchange timed out");
}

async fn exchange() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (frames_tx, frames) = tokio::sync::mpsc::channel(3);
    let (audio_tx, audio) = tokio::sync::mpsc::channel(4);
    let ready = Arc::new(AtomicBool::new(false));
    let keyframe = Arc::new(AtomicBool::new(true));
    let epoch = Arc::new(AtomicU64::new(0));
    let video = Video {
        settings: Settings {
            source: SourceId::Display(1),
            width: 320,
            height: 240,
            fps: 30,
            cursor: false,
            audio: true,
            follow: false,
            native: (320, 240),
            share: true,
        },
        frames,
        ready: ready.clone(),
        keyframe: keyframe.clone(),
        bitrate: Arc::new(AtomicU32::new(4_000_000)),
        audio: Some(audio),
        audio_epoch: epoch.clone(),
        failure: Arc::new(OnceLock::new()),
        stats: Arc::default(),
    };
    let sender_url = url.clone();
    let (changes_tx, changes) = tokio::sync::mpsc::channel(1);
    let (sender_status, mut sender_statuses) = tokio::sync::mpsc::unbounded_channel();
    let sender = tokio::spawn(async move {
        run_stream(
            credentials(1),
            Identity::generate(),
            Some(video),
            None,
            None,
            move |status| {
                let _ = sender_status.send(status);
            },
            sender_url,
            true,
            Some(changes),
        )
        .await
    });
    let delivery = Delivery::new();
    let (mut send_ws, send_udp, send_addr, _, mut soundshare) =
        connect(&listener, &delivery, 1).await;
    let (playback_tx, playback_rx) = std::sync::mpsc::sync_channel(8);
    let sink = Output::new(|| {});
    let viewer_sink = sink.clone();
    let (viewer_status, mut viewer_statuses) = tokio::sync::mpsc::unbounded_channel();
    let viewer = tokio::spawn(async move {
        run_stream(
            credentials(2),
            Identity::generate(),
            None,
            Some(viewer_sink),
            Some(playback_tx),
            move |status| {
                let _ = viewer_status.send(status);
            },
            url,
            true,
            None,
        )
        .await
    });
    let (mut view_ws, view_udp, view_addr, package, _) = connect(&listener, &delivery, 2).await;
    // An external MLS Add needs only the existing group ID and epoch; both clients
    // negotiate their actual commit/welcome rather than receiving precomputed media keys.
    let mut group = Dave::new(1, Some(2), 3).unwrap();
    group
        .session
        .set_external_sender(&delivery.external)
        .unwrap();
    let proposal = delivery.add_proposal(&group, &package);
    send_ws
        .send(Message::Binary(
            [&[0, 2, 27], proposal.as_slice()].concat().into(),
        ))
        .await
        .unwrap();
    let committed = message(&mut send_ws).await.into_data();
    let (commit, welcome) = Delivery::split(&committed);
    send_ws
        .send(Message::Binary(
            [&[0, 3, 29, 0, 0], commit.as_slice()].concat().into(),
        ))
        .await
        .unwrap();
    view_ws
        .send(Message::Binary(
            [&[0, 3, 30, 0, 0], welcome.as_slice()].concat().into(),
        ))
        .await
        .unwrap();
    // Subscribe before the sender announces its video source.
    let receiver = message(&mut view_ws).await;
    let receiver: Value = serde_json::from_str(receiver.to_text().unwrap()).unwrap();
    assert_eq!(
        receiver,
        json!({"op":12,"d":{"audio_ssrc":42,"video_ssrc":0,"rtx_ssrc":0,"streams":[]}})
    );
    let subscription = message(&mut view_ws).await;
    let subscription: Value = serde_json::from_str(subscription.to_text().unwrap()).unwrap();
    assert_eq!(subscription, json!({"op":15,"d":{"any":100}}));
    loop {
        let announcement = message(&mut send_ws).await;
        let mut value: Value = serde_json::from_str(announcement.to_text().unwrap()).unwrap();
        if value["op"] == 5 {
            assert_eq!(value["d"]["speaking"], 2);
            soundshare = true;
        } else {
            assert_eq!(value["op"], 12);
            assert!(
                soundshare,
                "Soundshare must be announced before media capture starts"
            );
            assert_eq!(value["d"]["audio_ssrc"], 41);
            assert_eq!(value["d"]["video_ssrc"], 51);
            assert_eq!(value["d"]["streams"][0]["max_resolution"]["width"], 320);
            value["d"]["user_id"] = json!("1");
            event(&mut view_ws, value).await;
            break;
        }
    }
    // Forward video only once the viewer explicitly requests the announced source.
    let subscription = message(&mut view_ws).await;
    let subscription: Value = serde_json::from_str(subscription.to_text().unwrap()).unwrap();
    assert_eq!(subscription, json!({"op":15,"d":{"any":100,"51":100}}));
    // An SFU probe has authenticated transport timing, but no valid DAVE media.
    // Exercise the actual UDP -> extension -> feedback path without admitting it
    // to media reconstruction or the primary source's reception report.
    let probe_header = [0x90, 96, 0, 1, 0, 0, 0, 0, 0, 0, 0, 51, 0xbe, 0xde, 0, 1];
    let probe = {
        use chacha20poly1305::{
            KeyInit, XChaCha20Poly1305, XNonce,
            aead::{Aead, Payload},
        };
        let nonce = [0x74; 24];
        let mut wire = probe_header.to_vec();
        let mut actual_nonce = [0; 24];
        actual_nonce[..4].copy_from_slice(&nonce[..4]);
        wire.extend(
            XChaCha20Poly1305::new((&[7; 32]).into())
                .encrypt(
                    XNonce::from_slice(&actual_nonce),
                    Payload {
                        msg: &[0x51, 0xff, 0xfe, 0, 0xde, 0xad],
                        aad: &probe_header,
                    },
                )
                .unwrap(),
        );
        wire.extend_from_slice(&nonce[..4]);
        wire
    };
    view_udp.send_to(&probe, view_addr).await.unwrap();
    // Sender-only sessions must keep receiving authenticated RTCP feedback after
    // discovery. An unrelated media SSRC must not force a keyframe from RustCord's encoder.
    assert!(ready.load(Ordering::Acquire));
    keyframe.store(false, Ordering::Release);
    let mut feedback = Encryption::new(&[7; 32]);
    for (media, expected, deadline) in [(52, false, 40), (51, true, 1000)] {
        let (header, body) = pli(42, media);
        send_udp
            .send_to(&feedback.seal_rtcp(&header, &body).unwrap(), send_addr)
            .await
            .unwrap();
        let requested = timeout(Duration::from_millis(deadline), async {
            let mut poll = tokio::time::interval(Duration::from_millis(2));
            while !keyframe.load(Ordering::Acquire) {
                poll.tick().await;
            }
        })
        .await;
        assert_eq!(requested.is_ok(), expected, "PLI media SSRC {media}");
    }
    // A receive-only stream must maintain UDP even without outgoing media or
    // keyframe requests. Echo native pong packets before verifying media below.
    let mut ping = [0; MAX_PACKET + 1];
    let mut ping_sequence = 0u32;
    let mut reception_reports = 0;
    let mut transport_reports = 0;
    timeout(Duration::from_secs(8), async {
        while ping_sequence < 2 || transport_reports == 0 {
            tokio::select! {
                result = view_udp.recv_from(&mut ping) => {
                    let (length, address) = result.unwrap();
                    assert_eq!(address, view_addr);
                    if length != 8 {
                        let control = Encryption::new(&[7; 32]).open_rtcp(&ping[..length]).expect("Authenticated viewer control");
                        if control[1] == 201 {
                            reception_reports += 1;
                            assert_eq!(&control[..4], &[0x80, 201, 0, 1]);
                            assert_eq!(&control[4..8], &42u32.to_be_bytes());
                        }
                        if control[..2] == [0x8f, 205] {
                            transport_reports += 1;
                            assert_eq!(&control[4..8], &42u32.to_be_bytes());
                            assert_eq!(&control[8..16], &[0, 0, 0, 0, 0xff, 0xfe, 0, 1]);
                            assert_eq!(&control[20..22], &[0xd0, 0]);
                            assert!(length <= 1200);
                        }
                        continue;
                    }
                    assert_eq!(&ping[..4], &[0x13, 0x37, 0xca, 0xfe]);
                    ping_sequence += 1;
                    assert_eq!(&ping[4..8], &ping_sequence.to_le_bytes());
                    ping[..4].copy_from_slice(&[0x13, 0x37, 0xf0, 0x0d]);
                    view_udp.send_to(&ping[..8], view_addr).await.unwrap();
                }
                _ = message(&mut send_ws) => {},
                _ = message(&mut view_ws) => {},
            }
        }
    })
    .await
    .expect("Idle viewer stopped maintaining UDP");
    assert!(
        reception_reports > 0,
        "viewer sent no authenticated reception reports"
    );
    let mut encoder = openh264::encoder::Encoder::with_api_config(
        openh264::OpenH264API::from_source(),
        openh264::encoder::EncoderConfig::new(),
    )
    .unwrap();
    let source = openh264::formats::YUVBuffer::new(320, 240);
    let mut encoded = Vec::new();
    encoder.encode(&source).unwrap().write_vec(&mut encoded);
    assert!(crate::video_codec::is_keyframe(&encoded));
    let mut tick = tokio::time::interval(Duration::from_millis(20));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let transport = Encryption::new(&[7; 32]);
    let mut packet = [0; MAX_PACKET + 1];
    let mut timestamp = 0;
    let mut heard = false;
    let mut audio_packets = 0;
    let mut video_packets = 0;
    let mut previous_audio: Option<(u16, u32)> = None;
    let mut clock_reports = Vec::new();
    loop {
        tokio::select! {
            _ = tick.tick() => {
                assert!(ready.load(Ordering::Acquire));
                let samples = (0..STREAM_AUDIO_FRAME).map(|i| ((i / 2) as f32 * if i % 2 == 0 { 0.06 } else { 0.1 }).sin() * 0.3).collect();
                let _ = audio_tx.try_send(AudioChunk { samples, epoch: epoch.load(Ordering::Acquire) });
                let _ = frames_tx.try_send(EncodedFrame { data: encoded.clone(), timestamp, captured: std::time::Instant::now(), keyframe: true });
                timestamp += 1800;
                while let Ok(frame) = playback_rx.try_recv() {
                    heard |= frame.samples.as_flattened().iter().any(|sample| sample.abs() > 0.01);
                }
                if heard && sink.latest().is_some() && audio_packets >= 3 && [41, 51].iter().all(|ssrc| clock_reports.contains(ssrc)) {
                    break;
                }
            }
            result = send_udp.recv_from(&mut packet) => {
                let (length, address) = result.unwrap();
                assert_eq!(address, send_addr);
                if length == 8 {
                    assert_eq!(&packet[..4], &[0x13, 0x37, 0xca, 0xfe]);
                    continue;
                }
                if packet[1] == 200 {
                    // What time it was at one point of the sound, or of the picture.
                    let report = transport.open_rtcp(&packet[..length]).expect("Authenticated clock report");
                    assert_eq!((report.len(), &report[..4]), (28, &[0x80, 200, 0, 6][..]));
                    clock_reports.push(u32::from_be_bytes(report[4..8].try_into().unwrap()));
                    view_udp.send_to(&packet[..length], view_addr).await.unwrap();
                    continue;
                }
                let rtp = transport.open(&packet[..length]).expect("Authenticated RTP");
                match rtp.payload_type {
                    120 => {
                        assert_eq!(rtp.ssrc, 41);
                        assert_eq!(packet[0] & 0x10, 0x10);
                        assert_eq!(&packet[12..16], &[0xbe, 0xde, 0, 1]);
                        if let Some((sequence, timestamp)) = previous_audio {
                            assert_eq!(rtp.sequence, sequence.wrapping_add(1));
                            let elapsed = rtp.timestamp.wrapping_sub(timestamp);
                            assert!(elapsed > 0 && elapsed.is_multiple_of(960));
                        }
                        previous_audio = Some((rtp.sequence, rtp.timestamp));
                        audio_packets += 1;
                    }
                    101 => {
                        assert_eq!(rtp.ssrc, 51);
                        video_packets += 1;
                    }
                    other => panic!("Unexpected RTP payload type: {other}"),
                }
                view_udp.send_to(&packet[..length], view_addr).await.unwrap();
            }
            _ = message(&mut send_ws) => {},
            _ = message(&mut view_ws) => {},
        }
    }
    assert!(audio_packets > 0 && video_packets > 0);
    let picture = sink.latest().unwrap();
    assert_eq!(
        (picture.width, picture.height, picture.bytes.len()),
        (320, 240, 320 * 240 * 4)
    );
    // Another source and quality mid-stream: the same connection announces them again, with
    // the same SSRCs, and the capture's frames carry on.
    changes_tx
        .send(Settings { source: SourceId::Window(2), width: 640, height: 480, fps: 15, cursor: false, audio: false, follow: false, native: (640, 480), share: true })
        .await
        .unwrap();
    let announcement = loop {
        let value: Value = serde_json::from_str(message(&mut send_ws).await.to_text().unwrap()).unwrap();
        if value["op"] == 12 {
            break value;
        }
        assert_eq!(value["op"], 5);
    };
    assert_eq!((announcement["d"]["audio_ssrc"].as_u64(), announcement["d"]["video_ssrc"].as_u64()), (Some(41), Some(51)));
    let stream = &announcement["d"]["streams"][0];
    assert_eq!((&stream["max_resolution"]["width"], &stream["max_resolution"]["height"], &stream["max_framerate"]), (&json!(640), &json!(480), &json!(15)));
    let new_timestamp = 90_000_000;
    loop {
        tokio::select! {
            _ = tick.tick() => {
                let _ = frames_tx.try_send(EncodedFrame { data: encoded.clone(), timestamp: new_timestamp, captured: std::time::Instant::now(), keyframe: true });
            }
            result = send_udp.recv_from(&mut packet) => {
                let (length, _) = result.unwrap();
                if length != 8 && transport.open(&packet[..length]).is_some_and(|rtp| rtp.payload_type == 101 && rtp.timestamp == new_timestamp) {
                    break;
                }
            }
        }
    }
    send_ws.close(None).await.unwrap();
    view_ws.close(None).await.unwrap();
    assert_eq!(
        sender.await.unwrap(),
        Err("Discord stream connection closed")
    );
    assert_eq!(
        viewer.await.unwrap(),
        Err("Discord stream connection closed")
    );
    // Both reached readiness and reported heartbeat round trips.
    let collect = |statuses: &mut tokio::sync::mpsc::UnboundedReceiver<StreamStatus>| {
        let mut seen = Vec::new();
        while let Ok(status) = statuses.try_recv() {
            seen.push(status);
        }
        seen
    };
    for seen in [collect(&mut sender_statuses), collect(&mut viewer_statuses)] {
        assert_eq!(seen[0], StreamStatus::Connecting);
        assert!(seen.contains(&StreamStatus::Ready), "{seen:?}");
    }
}

/// Sound left waiting by a hiccup catches up instead of staying late until the share ends;
/// sound that is on time goes out sample for sample.
#[test]
fn shared_sound_that_fell_behind_catches_up() {
    let play = |left: usize| {
        let mut audio = share_encoder(true).unwrap().unwrap();
        let mut at = 0u32;
        let mut more = |audio: &mut StreamAudio, samples: usize| {
            for _ in 0..samples / 2 {
                let value = (at as f32 * 0.02).sin() * 0.5;
                audio.pending.extend([value, -value]);
                at += 1;
            }
        };
        more(&mut audio, left);
        let mut out = Vec::new();
        let mut ages = Vec::new();
        for _ in 0..50 * 20 {
            more(&mut audio, STREAM_AUDIO_FRAME);
            out.extend(audio.frame().expect("a whole frame waits"));
            ages.push(audio.age);
        }
        (out, ages)
    };
    let (on_time, ages) = play(0);
    for (i, pair) in on_time.as_chunks::<2>().0.iter().enumerate() {
        let value = (i as f32 * 0.02).sin() * 0.5;
        assert_eq!(*pair, [value, -value]);
    }
    assert!(ages.iter().all(|age| *age == Duration::from_millis(20)));
    // 60 ms behind: a second of watching, then 5 ms closer every second.
    let (late, ages) = play(STREAM_AUDIO_FRAME * 3);
    assert_eq!(ages[0], Duration::from_millis(80));
    assert_eq!(ages[49], Duration::from_millis(80), "not before it was watched for a second");
    assert!(*ages.last().unwrap() <= Duration::from_millis(31), "{:?}", ages.last());
    // No sample is dropped or repeated on the way: the wave never jumps.
    let worst = late.as_chunks::<2>().0.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0, f32::max);
    assert!(worst < 0.0125, "{worst}");
}

/// Another application shared: what still waits from the one before isn't heard any more.
#[test]
fn sound_of_the_last_source_is_left_behind() {
    let (send, mut source) = tokio::sync::mpsc::channel(8);
    let mut audio = share_encoder(true).unwrap().unwrap();
    let chunk = |epoch: u64, level: f32| crate::screen::AudioChunk { epoch, samples: vec![level; STREAM_AUDIO_FRAME].into() };
    for _ in 0..3 {
        send.try_send(chunk(0, 0.25)).unwrap();
    }
    assert_eq!(audio.next(&mut source, 0, true, Instant::now()), Some([0.25; STREAM_AUDIO_FRAME]));
    audio.catching_up = true;
    send.try_send(chunk(0, 0.25)).unwrap();
    assert_eq!(audio.next(&mut source, 1, true, Instant::now()), None, "all of it from the last one");
    assert!(!audio.catching_up);
    send.try_send(chunk(1, 0.5)).unwrap();
    assert_eq!(audio.next(&mut source, 1, true, Instant::now()), Some([0.5; STREAM_AUDIO_FRAME]));
}

#[tokio::test]
async fn capture_failure_ends_the_stream_with_its_reason() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (frames_tx, frames) = tokio::sync::mpsc::channel(3);
    let failure = Arc::new(OnceLock::new());
    let video = Video {
        settings: Settings {
            source: SourceId::Window(1),
            width: 320,
            height: 240,
            fps: 30,
            cursor: false,
            audio: false,
            follow: false,
            native: (320, 240),
            share: true,
        },
        frames,
        ready: Arc::new(AtomicBool::new(false)),
        keyframe: Arc::new(AtomicBool::new(true)),
        bitrate: Arc::new(AtomicU32::new(4_000_000)),
        audio: None,
        audio_epoch: Arc::new(AtomicU64::new(0)),
        failure: failure.clone(),
        stats: Arc::default(),
    };
    let sender = tokio::spawn(run_stream(
        credentials(1),
        Identity::generate(),
        Some(video),
        None,
        None,
        |_| {},
        url,
        true,
        None,
    ));
    let (tcp, _) = listener.accept().await.unwrap();
    let _ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
    failure
        .set("The selected screen or window stopped sharing")
        .unwrap();
    drop(frames_tx);
    assert_eq!(
        timeout(Duration::from_secs(5), sender)
            .await
            .unwrap()
            .unwrap(),
        Err("The selected screen or window stopped sharing")
    );
}
