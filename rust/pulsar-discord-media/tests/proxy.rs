use base64::Engine;
use openssl::ssl::{SslConnector, SslMethod, SslVerifyMode};
use pulsar_discord_media::flags::{render_flags_conf, sync_flags_file};
use pulsar_discord_media::media::{
    cache_key, decide_plan, is_video_candidate, prune_cache_dir, FfprobeFormat, FfprobeOutput,
    FfprobeStream, MediaConfig, TranscodePlan,
};
use pulsar_discord_media::proxy::{build_upstream_agent, parse_byte_range, render_pac, ByteRange};
use pulsar_discord_media::tls::LocalIdentity;
use pulsar_discord_media::{start, ServiceConfig};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

fn tmp_dir(tag: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!(
        "pulsar-discord-media-test-{tag}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&base).unwrap();
    base
}

fn stream(
    kind: &str,
    codec: &str,
    pix_fmt: Option<&str>,
    profile: Option<&str>,
    w: Option<u32>,
    h: Option<u32>,
) -> FfprobeStream {
    FfprobeStream {
        codec_type: Some(kind.into()),
        codec_name: Some(codec.into()),
        pix_fmt: pix_fmt.map(String::from),
        profile: profile.map(String::from),
        width: w,
        height: h,
    }
}

#[test]
fn upstream_agent_uses_native_tls_without_panicking_on_https() {
    // Regression: ureq 3 defaults to Rustls even when compiled with native-tls
    // only, panicking on the first https:// request unless NativeTls is set.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let accept_handle = std::thread::spawn(move || {
        // Close immediately after accepting so TLS fails with an I/O error
        // rather than a Rustls panic.
        let _ = listener.accept();
    });
    let agent = build_upstream_agent();
    let res = agent.get(&format!("https://127.0.0.1:{port}/")).call();
    assert!(res.is_err());
    let _ = accept_handle.join();
}

#[test]
fn identity_persists_with_0600_key_and_stable_spki() {
    let dir = tmp_dir("tls");
    let first = LocalIdentity::load_or_create(&dir).unwrap();
    let mode = fs::metadata(dir.join("key.pem"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);

    let second = LocalIdentity::load_or_create(&dir).unwrap();
    assert_eq!(first.spki_sha256_b64, second.spki_sha256_b64);
    assert!(!first.spki_sha256_b64.is_empty());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn flags_conf_preserves_existing_user_flags_and_is_idempotent() {
    let dir = tmp_dir("flags");
    let path = dir.join("discord-flags.conf");
    let initial = "# User note\n--disable-gpu-memory-buffer-video-frames\n";
    fs::write(&path, initial).unwrap();

    assert!(sync_flags_file(&path, 47291, "PIN_ONE").unwrap());
    let after = fs::read_to_string(&path).unwrap();
    assert!(after.contains("# User note"));
    assert!(after.contains("--disable-gpu-memory-buffer-video-frames"));
    assert!(after.contains("--proxy-pac-url=http://127.0.0.1:47291/proxy.pac"));
    assert!(after.contains("--ignore-certificate-errors-spki-list=PIN_ONE"));

    // Idempotent when nothing changed.
    assert!(!sync_flags_file(&path, 47291, "PIN_ONE").unwrap());

    // Updating port/pin replaces only the managed block.
    assert!(sync_flags_file(&path, 47292, "PIN_TWO").unwrap());
    let updated = fs::read_to_string(&path).unwrap();
    assert!(updated.contains("--disable-gpu-memory-buffer-video-frames"));
    assert!(!updated.contains("PIN_ONE"));
    assert!(updated.contains("PIN_TWO"));
    assert_eq!(updated.matches("# BEGIN pulsar-discord-media").count(), 1);

    let fresh = render_flags_conf("", 47291, "PIN_X");
    assert!(fresh.starts_with("# BEGIN pulsar-discord-media\n"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn video_candidate_and_cache_key_ignore_thumbnails_and_signatures() {
    assert!(is_video_candidate(
        "/attachments/1/2/Arma_Reforger.mp4?ex=aaa&is=bbb&hm=ccc"
    ));
    assert!(is_video_candidate("/attachments/1/2/IMG_001.MOV?ex=1"));
    assert!(is_video_candidate("/attachments/1/2/clip.mkv"));

    // Discord poster thumbnails request the video path with ?format=webp/png.
    assert!(!is_video_candidate(
        "/attachments/1/2/Arma_Reforger.mp4?ex=aaa&format=webp&width=800"
    ));
    assert!(!is_video_candidate(
        "/attachments/1/2/clip.mov?format=png"
    ));
    assert!(!is_video_candidate("/avatars/1/abc.webp"));
    assert!(!is_video_candidate("/attachments/1/2/photo.png"));

    assert_eq!(
        cache_key("cdn.discordapp.com", "/attachments/1/2/clip.mp4?ex=1&hm=a"),
        cache_key("cdn.discordapp.com", "/attachments/1/2/clip.mp4?ex=2&hm=b"),
    );
}

#[test]
fn codec_plan_handles_hevc_10bit_444_mkv_and_playable_clips() {
    let max = 250 * 1024 * 1024;

    // ShadowPlay HEVC + AAC (the exact failing Arma Reforger clip)
    let hevc = FfprobeOutput {
        streams: vec![
            stream("video", "hevc", Some("yuvj420p"), Some("Main"), Some(1920), Some(1080)),
            stream("audio", "aac", None, Some("LC"), None, None),
        ],
        format: Some(FfprobeFormat {
            size: Some("46615661".into()),
        }),
    };
    assert_eq!(
        decide_plan(&hevc, "/attachments/1/2/arma.mp4", max),
        TranscodePlan::Transcode {
            copy_video: false,
            copy_audio: true,
        }
    );

    // Standard 8-bit 4:2:0 H.264 + AAC -> passthrough
    let h264_ok = FfprobeOutput {
        streams: vec![
            stream("video", "h264", Some("yuv420p"), Some("High"), Some(1920), Some(1080)),
            stream("audio", "aac", None, None, None, None),
        ],
        format: None,
    };
    assert_eq!(
        decide_plan(&h264_ok, "/attachments/1/2/ok.mp4", max),
        TranscodePlan::Passthrough
    );

    // 10-bit H.264 (OpenH264 cannot decode) -> transcode video, copy audio
    let h264_10bit = FfprobeOutput {
        streams: vec![
            stream("video", "h264", Some("yuv420p10le"), Some("High 10"), Some(1920), Some(1080)),
            stream("audio", "aac", None, None, None, None),
        ],
        format: None,
    };
    assert_eq!(
        decide_plan(&h264_10bit, "/attachments/1/2/tenbit.mp4", max),
        TranscodePlan::Transcode {
            copy_video: false,
            copy_audio: true,
        }
    );

    // 4:4:4 H.264 screen recording -> transcode video
    let h264_444 = FfprobeOutput {
        streams: vec![stream(
            "video",
            "h264",
            Some("yuv444p"),
            Some("High 4:4:4 Predictive"),
            Some(1920),
            Some(1080),
        )],
        format: None,
    };
    assert_eq!(
        decide_plan(&h264_444, "/attachments/1/2/obs.mp4", max),
        TranscodePlan::Transcode {
            copy_video: false,
            copy_audio: true,
        }
    );

    // VP9 + Opus -> passthrough
    let vp9 = FfprobeOutput {
        streams: vec![
            stream("video", "vp9", Some("yuv420p"), None, Some(1920), Some(1080)),
            stream("audio", "opus", None, None, None, None),
        ],
        format: None,
    };
    assert_eq!(
        decide_plan(&vp9, "/attachments/1/2/vp9.mp4", max),
        TranscodePlan::Passthrough
    );

    // MKV wrapping playable H.264 + AAC -> fast remux (copy both!)
    assert_eq!(
        decide_plan(&h264_ok, "/attachments/1/2/clip.mkv", max),
        TranscodePlan::Transcode {
            copy_video: true,
            copy_audio: true,
        }
    );

    // AC-3 audio with playable H.264 -> copy video, transcode audio
    let ac3 = FfprobeOutput {
        streams: vec![
            stream("video", "h264", Some("yuv420p"), Some("Main"), Some(1280), Some(720)),
            stream("audio", "ac3", None, None, None, None),
        ],
        format: None,
    };
    assert_eq!(
        decide_plan(&ac3, "/attachments/1/2/ac3.mp4", max),
        TranscodePlan::Transcode {
            copy_video: true,
            copy_audio: false,
        }
    );

    // Oversized file -> fail open to passthrough
    let huge = FfprobeOutput {
        streams: vec![stream("video", "hevc", Some("yuv420p"), Some("Main"), Some(1920), Some(1080))],
        format: Some(FfprobeFormat {
            size: Some((max + 1).to_string()),
        }),
    };
    assert_eq!(
        decide_plan(&huge, "/attachments/1/2/huge.mp4", max),
        TranscodePlan::Passthrough
    );
}

#[test]
fn byte_range_parsing_and_lru_prune() {
    assert_eq!(parse_byte_range("bytes=0-9", 100), Some(ByteRange::Range(0, 9)));
    assert_eq!(parse_byte_range("bytes=50-", 100), Some(ByteRange::Range(50, 99)));
    assert_eq!(parse_byte_range("bytes=-10", 100), Some(ByteRange::Range(90, 99)));
    assert_eq!(parse_byte_range("bytes=0-999", 100), Some(ByteRange::Range(0, 99)));
    assert_eq!(parse_byte_range("bytes=100-", 100), Some(ByteRange::Unsatisfiable));
    assert_eq!(parse_byte_range("bytes=20-10", 100), Some(ByteRange::Unsatisfiable));

    let dir = tmp_dir("lru");
    fs::write(dir.join("old.mp4"), vec![b'a'; 100]).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    fs::write(dir.join("mid.mp4"), vec![b'b'; 100]).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    fs::write(dir.join("new.mp4"), vec![b'c'; 100]).unwrap();

    let removed = prune_cache_dir(&dir, 200).unwrap();
    assert_eq!(removed, 1);
    assert!(!dir.join("old.mp4").exists());
    assert!(dir.join("mid.mp4").exists());
    assert!(dir.join("new.mp4").exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn pac_connect_allowlist_and_end_to_end_tls_transcode_range() {
    let dir = tmp_dir("e2e");
    let state_dir = dir.join("state");
    let cache_dir = dir.join("cache");
    let flags_path = dir.join("discord-flags.conf");

    // 1. Mock upstream HTTP server serving a PNG and an HEVC MP4 placeholder.
    let upstream_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_hits = Arc::new(AtomicUsize::new(0));
    let upstream_hits_bg = Arc::clone(&upstream_hits);
    std::thread::spawn(move || {
        for stream in upstream_listener.incoming().flatten() {
            upstream_hits_bg.fetch_add(1, Ordering::Relaxed);
            let mut reader = BufReader::new(stream);
            let mut first = String::new();
            if reader.read_line(&mut first).is_err() {
                continue;
            }
            loop {
                let mut h = String::new();
                if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                    break;
                }
            }
            let target = first.split_whitespace().nth(1).unwrap_or("/");
            let mut w = reader.into_inner();
            if target.starts_with("/avatars/1.png") {
                let body = b"PNGDATA123";
                let _ = write!(
                    w,
                    "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = w.write_all(body);
            } else {
                let body = b"ORIGINAL_HEVC_BYTES";
                let _ = write!(
                    w,
                    "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = w.write_all(body);
            }
        }
    });

    // 2. Stub ffprobe (reports HEVC + AAC) and stub ffmpeg (records call count
    //    and writes deterministic transcoded MP4 bytes to the last arg).
    let ffprobe_stub = dir.join("ffprobe-stub");
    fs::write(
        &ffprobe_stub,
        "#!/bin/sh\nprintf '{\"streams\":[{\"codec_type\":\"video\",\"codec_name\":\"hevc\",\"pix_fmt\":\"yuvj420p\",\"profile\":\"Main\",\"width\":1920,\"height\":1080},{\"codec_type\":\"audio\",\"codec_name\":\"aac\"}],\"format\":{\"size\":\"1024\"}}'\n",
    )
    .unwrap();
    fs::set_permissions(&ffprobe_stub, fs::Permissions::from_mode(0o755)).unwrap();

    let counter_file = dir.join("ffmpeg-calls.log");
    let ffmpeg_stub = dir.join("ffmpeg-stub");
    fs::write(
        &ffmpeg_stub,
        format!(
            "#!/bin/sh\necho x >> '{}'\nfor last; do :; done\nprintf 'TRANSCODED_H264_PAYLOAD_0123456789' > \"$last\"\n",
            counter_file.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&ffmpeg_stub, fs::Permissions::from_mode(0o755)).unwrap();

    let mut media = MediaConfig::new(cache_dir.clone());
    media.ffprobe_bin = ffprobe_stub.to_string_lossy().into_owned();
    media.ffmpeg_bin = ffmpeg_stub.to_string_lossy().into_owned();

    let server = start(ServiceConfig {
        home: dir.clone(),
        state_dir,
        cache_dir,
        flags_path,
        preferred_port: 0,
        sync_flags: false,
        media,
        upstream_base_override: Some(format!("http://127.0.0.1:{upstream_port}")),
    })
    .unwrap();

    // 3. /proxy.pac serves CDN-only PAC with DIRECT fallback.
    {
        let mut s = TcpStream::connect(("127.0.0.1", server.port)).unwrap();
        write!(s, "GET /proxy.pac HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(resp.contains(&render_pac(server.port)));
    }

    // 4. Disallowed host and non-443 port are refused with 403.
    for bad in ["example.com:443", "discord.com:443", "cdn.discordapp.com:80"] {
        let mut s = TcpStream::connect(("127.0.0.1", server.port)).unwrap();
        write!(s, "CONNECT {bad} HTTP/1.1\r\nHost: {bad}\r\n\r\n").unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("HTTP/1.1 403 Forbidden\r\n"), "bad={bad} resp={resp}");
    }

    // 5. CONNECT cdn.discordapp.com:443 -> TLS handshake -> verify SPKI pin,
    //    pass through PNG, transcode HEVC MP4, serve 206 Range, and hit cache
    //    on rotated signature.
    let mut raw = TcpStream::connect(("127.0.0.1", server.port)).unwrap();
    write!(
        raw,
        "CONNECT cdn.discordapp.com:443 HTTP/1.1\r\nHost: cdn.discordapp.com:443\r\n\r\n"
    )
    .unwrap();
    raw.flush().unwrap();
    let mut connect_line = String::new();
    {
        let mut br = BufReader::new(raw.try_clone().unwrap());
        br.read_line(&mut connect_line).unwrap();
        let mut blank = String::new();
        br.read_line(&mut blank).unwrap();
    }
    assert!(connect_line.starts_with("HTTP/1.1 200"), "got {connect_line}");

    let mut conn_builder = SslConnector::builder(SslMethod::tls()).unwrap();
    conn_builder.set_verify(SslVerifyMode::NONE);
    let connector = conn_builder.build();
    let mut tls = connector.connect("cdn.discordapp.com", raw).unwrap();

    // Verify presented leaf cert SPKI matches the pin written to discord-flags.conf.
    let peer_cert = tls.ssl().peer_certificate().unwrap();
    let peer_spki = peer_cert.public_key().unwrap().public_key_to_der().unwrap();
    let peer_pin = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(&peer_spki));
    assert_eq!(peer_pin, server.spki_pin);

    // 5a. Non-video PNG passes through untouched.
    write!(
        tls,
        "GET /avatars/1.png HTTP/1.1\r\nHost: cdn.discordapp.com\r\nConnection: keep-alive\r\n\r\n"
    )
    .unwrap();
    tls.flush().unwrap();
    let (status1, body1) = read_one_http_response(&mut tls);
    assert!(status1.starts_with("HTTP/1.1 200 OK"), "status1={status1}");
    assert_eq!(body1, b"PNGDATA123");

    // 5b. HEVC video with Range header triggers transcode and returns 206 Partial Content.
    write!(
        tls,
        "GET /attachments/1/2/arma.mp4?ex=first HTTP/1.1\r\nHost: cdn.discordapp.com\r\nRange: bytes=0-9\r\nConnection: keep-alive\r\n\r\n"
    )
    .unwrap();
    tls.flush().unwrap();
    let (status2, body2) = read_one_http_response(&mut tls);
    assert!(status2.starts_with("HTTP/1.1 206 Partial Content"), "status2={status2}");
    assert_eq!(body2, b"TRANSCODED");

    // 5c. Rotated query signature hits disk cache (ffmpeg still invoked only once).
    write!(
        tls,
        "GET /attachments/1/2/arma.mp4?ex=second HTTP/1.1\r\nHost: cdn.discordapp.com\r\nRange: bytes=11-14\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    tls.flush().unwrap();
    let (status3, body3) = read_one_http_response(&mut tls);
    assert!(status3.starts_with("HTTP/1.1 206 Partial Content"), "status3={status3}");
    assert_eq!(body3, b"H264");

    let calls = fs::read_to_string(&counter_file).unwrap();
    assert_eq!(calls.lines().count(), 1, "ffmpeg should run once and cache");

    server.stop();
    let _ = fs::remove_dir_all(&dir);
}

fn read_one_http_response<R: Read>(stream: &mut R) -> (String, Vec<u8>) {
    let mut header_bytes = Vec::new();
    let mut b = [0u8; 1];
    while !header_bytes.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut b).unwrap();
        header_bytes.push(b[0]);
    }
    let header_str = String::from_utf8(header_bytes).unwrap();
    let mut lines = header_str.lines();
    let status = lines.next().unwrap().to_string();
    let mut content_len = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().unwrap();
            }
        }
    }
    let mut body = vec![0u8; content_len];
    stream.read_exact(&mut body).unwrap();
    (status, body)
}
