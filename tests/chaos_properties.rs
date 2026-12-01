#![cfg(unix)]
#![allow(
    clippy::let_underscore_must_use,
    clippy::unused_result_ok,
    clippy::map_err_ignore,
    reason = "test code: a discarded error fails the assertion after it, and no user data is at stake"
)]

use orx_host_proto::*;
use std::io::{self, Read};
#[path = "../src/engine/runtime/chaos/rng.rs"]
mod rng;
use rng::Rng;

struct Fragments<'a> {
    bytes: &'a [u8],
    width: usize,
    interrupted: bool,
}
impl Read for Fragments<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.interrupted = !self.interrupted;
        if self.interrupted {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let len = out.len().min(self.width);
        self.bytes.read(&mut out[..len])
    }
}

fn check_frame<T: serde::de::DeserializeOwned + serde::Serialize + std::fmt::Debug + PartialEq>(
    frame: &[u8],
    width: usize,
    seed: u64,
    case: usize,
) {
    let expected = if frame.is_empty() {
        Ok(None)
    } else if frame.len() < 4 {
        Err(io::ErrorKind::UnexpectedEof)
    } else {
        let len = u32::from_be_bytes(frame[..4].try_into().unwrap()) as usize;
        if len == 0 || len > MAX_FRAME_LEN {
            Err(io::ErrorKind::InvalidData)
        } else if frame.len() - 4 < len {
            Err(io::ErrorKind::UnexpectedEof)
        } else {
            serde_json::from_slice::<T>(&frame[4..4 + len])
                .map(Some)
                .map_err(|_| io::ErrorKind::InvalidData)
        }
    };
    let mut fragments = Fragments {
        bytes: frame,
        width,
        interrupted: false,
    };
    let actual = read_frame::<T>(&mut fragments).map_err(|e| e.kind());
    assert_eq!(actual, expected, "seed={seed} case={case} bytes={frame:?}");
    if let Ok(Some(parsed)) = actual {
        let mut encoded = Vec::new();
        write_frame(&mut encoded, &parsed).unwrap();
        assert_eq!(
            read_frame::<T>(&mut encoded.as_slice()).unwrap(),
            Some(parsed)
        );
    }
}

fn request(rng: &mut Rng) -> Message<Request> {
    let run = format!("r-{}", rng.next());
    let body = match rng.next() % 8 {
        0 => Request::Hello {
            proto: rng.next() as u32,
        },
        1 => Request::Launch(LaunchIntent {
            run,
            digest: format!("{:x}", rng.next()),
            run_sh: "printf 'λ\\n'".into(),
            env: std::collections::BTreeMap::from([("KEY".into(), format!("{}", rng.next()))]),
            source: None,
            cancel_sh: None,
        }),
        2 => Request::ReadLog {
            target: LogTarget::Run(run),
            file: LogFile::Log,
            ident: None,
            range: ByteRange {
                start: rng.next(),
                end: rng.next(),
            },
            anchor: Some([rng.next() as u8; 64]),
        },
        3 => Request::Exec {
            command: run,
            stdin: (0..rng.next() % 128).map(|_| rng.next() as u8).collect(),
            timeout_ms: rng.next() as u32,
        },
        4 => Request::PutBlob {
            sha: run,
            offset: rng.next(),
            bytes: vec![rng.next() as u8; rng.next() as usize % 128],
        },
        5 => Request::Cancel { run },
        6 => Request::Changes {
            watch: vec![],
            follow_logs: vec![run],
            wait_ms: rng.next() as u32,
        },
        _ => Request::SlurmSubmit {
            intent: LaunchIntent {
                run,
                digest: format!("{:x}", rng.next()),
                run_sh: "true".into(),
                env: Default::default(),
                source: None,
                cancel_sh: None,
            },
            directives: "#SBATCH --job-name=r\n".into(),
        },
    };
    Message {
        id: rng.next(),
        body,
    }
}

fn response(rng: &mut Rng) -> Message<Response> {
    let body = match rng.next() % 8 {
        0 => Response::Hello {
            proto: rng.next() as u32,
            binary_sha: format!("{}", rng.next()),
            boot_id: "boot".into(),
            os: "Linux".into(),
            arch: "aarch64".into(),
            kernel: "test".into(),
        },
        1 => Response::ReadLog {
            page: LogPage::Data {
                len: None,
                ident: FileIdent {
                    dev: rng.next(),
                    ino: rng.next(),
                },
                start: rng.next(),
                bytes: (0..rng.next() % 256).map(|_| rng.next() as u8).collect(),
                eof: rng.next() & 1 == 0,
            },
        },
        2 => Response::ReadLog {
            page: LogPage::Reset { info: None },
        },
        3 => Response::Error {
            code: ErrorCode::Io,
            message: format!("error-{}\nλ", rng.next()),
        },
        4 => Response::Cancel {
            outcome: CancelAck::Accepted,
        },
        5 => Response::Launch {
            summary: Summary {
                signals: None,
                started_at: None,
                state: RunState::Unreconciled {
                    detail: "missing receipt".into(),
                },
                log_len: Some(rng.next()),
                notify_len: rng.next(),
                cleanup: None,
            },
        },
        6 => Response::Exec {
            result: ExecResult {
                code: Some(rng.next() as i32),
                signal: None,
                timed_out: false,
                stdout: vec![rng.next() as u8; 32],
                stderr: vec![],
                stdout_truncated: false,
                stderr_truncated: false,
            },
        },
        _ => Response::SlurmQueue { jobs: vec![] },
    };
    Message {
        id: rng.next(),
        body,
    }
}

#[test]
fn seeded_consecutive_frames_preserve_boundaries() {
    let seed = 0x5513827cc8bed129;
    let mut rng = Rng(seed);
    for case in 0..1000 {
        let requests = [request(&mut rng), request(&mut rng)];
        let responses = [response(&mut rng), response(&mut rng)];
        let mut bytes = Vec::new();
        for value in &requests {
            write_frame(&mut bytes, value).unwrap();
        }
        for value in &responses {
            write_frame(&mut bytes, value).unwrap();
        }
        let mut reader = Fragments {
            bytes: &bytes,
            width: 1 + rng.next() as usize % 31,
            interrupted: false,
        };
        for value in requests {
            assert_eq!(
                read_frame::<Message<Request>>(&mut reader).unwrap(),
                Some(value),
                "seed={seed} case={case}"
            );
        }
        for value in responses {
            assert_eq!(
                read_frame::<Message<Response>>(&mut reader).unwrap(),
                Some(value),
                "seed={seed} case={case}"
            );
        }
        assert!(read_frame::<Message<Request>>(&mut reader)
            .unwrap()
            .is_none());
    }
}

#[test]
fn seeded_frame_decoder_matches_length_and_json_oracle() {
    let seed = 0xb857ac092a772813;
    let mut rng = Rng(seed);
    for case in 0..5000 {
        let mut frame = Vec::new();
        if rng.next() & 1 == 0 {
            write_frame(&mut frame, &request(&mut rng)).unwrap();
        } else {
            write_frame(&mut frame, &response(&mut rng)).unwrap();
        }
        match rng.next() % 5 {
            0 => {
                let len = rng.next() as usize % frame.len();
                frame.truncate(len);
            }
            1 => {
                let index = rng.next() as usize % frame.len();
                frame[index] ^= (rng.next() as u8) | 1;
            }
            2 => {
                let length = [0, MAX_FRAME_LEN as u32 + 1, u32::MAX][rng.next() as usize % 3];
                frame[..4].copy_from_slice(&length.to_be_bytes());
            }
            3 => {
                for byte in &mut frame[4..] {
                    *byte = rng.next() as u8;
                }
            }
            _ => {}
        }
        let width = 1 + rng.next() as usize % 17;
        check_frame::<Message<Request>>(&frame, width, seed, case);
        check_frame::<Message<Response>>(&frame, width, seed, case);
    }
}

#[test]
fn seeded_byte_fields_use_base64_and_round_trip_arbitrary_bytes() {
    let mut rng = Rng(0x7a3f819ceab20d64);
    for _ in 0..512 {
        let bytes: Vec<_> = (0..rng.next() % 2048).map(|_| rng.next() as u8).collect();
        for body in [
            Request::Exec {
                command: "cat".into(),
                stdin: bytes.clone(),
                timeout_ms: 1,
            },
            Request::PutBlob {
                sha: "sha".into(),
                offset: 0,
                bytes: bytes.clone(),
            },
            Request::ReadLog {
                target: LogTarget::Run("r".into()),
                file: LogFile::Log,
                ident: None,
                range: ByteRange { start: 0, end: 64 },
                anchor: Some(std::array::from_fn(|_| rng.next() as u8)),
            },
        ] {
            let value = serde_json::to_value(&body).unwrap();
            for key in ["stdin", "bytes", "anchor"] {
                if let Some(value) = value.get(key) {
                    assert!(value.is_string());
                }
            }
            assert_eq!(serde_json::from_value::<Request>(value).unwrap(), body);
        }
        let result = ExecResult {
            code: Some(0),
            signal: None,
            timed_out: false,
            stdout: bytes.clone(),
            stderr: bytes,
            stdout_truncated: false,
            stderr_truncated: false,
        };
        let value = serde_json::to_value(&result).unwrap();
        assert!(value["stdout"].is_string());
        assert!(value["stderr"].is_string());
        assert_eq!(serde_json::from_value::<ExecResult>(value).unwrap(), result);
    }
}
