//! Single-instance localhost IPC for forwarding browser `magnet:` links and
//! double-clicked `.torrent` files straight into the running DYI instance.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

const MAX_IPC_LINE_BYTES: u64 = 8192;

fn ipc_port_file() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let dir = PathBuf::from(local).join("dyi-lab");
        let _ = std::fs::create_dir_all(&dir);
        return dir.join("ipc_port");
    }
    PathBuf::from("ipc_port")
}

/// Inspect CLI args for a `magnet:?` link or `.torrent` file path.
/// If another GlassIsland DYI instance is already running, forward the payload to it
/// and return `CliAction::ForwardedAndExit`. Otherwise return `CliAction::StartWith(Option<String>)`.
pub enum CliAction {
    ForwardedAndExit,
    StartWith(Option<String>),
}

pub fn check_cli_or_forward_to_running() -> CliAction {
    let payload = std::env::args().skip(1).find(|arg| {
        let t = arg.trim().trim_matches('"');
        t.starts_with("magnet:?") || t.to_ascii_lowercase().ends_with(".torrent")
    });

    let Some(raw) = payload else {
        return CliAction::StartWith(None);
    };
    let clean = raw.trim().trim_matches('"').to_string();

    if let Ok(port_str) = std::fs::read_to_string(ipc_port_file()) {
        if let Ok(port) = port_str.trim().parse::<u16>() {
            let addr = SocketAddr::from(([127, 0, 0, 1], port));
            if let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(350)) {
                let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
                let line = format!("OPEN\t{}\n", clean.replace(['\r', '\n'], ""));
                if stream.write_all(line.as_bytes()).is_ok() {
                    let mut reader = BufReader::new(stream);
                    let mut ack = String::new();
                    if reader.read_line(&mut ack).is_ok() && ack.trim() == "OK" {
                        return CliAction::ForwardedAndExit;
                    }
                }
            }
        }
    }

    CliAction::StartWith(Some(clean))
}

pub struct SingleInstanceIpc {
    inbox: Arc<Mutex<VecDeque<String>>>,
    shutdown: Arc<AtomicBool>,
    port: u16,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl SingleInstanceIpc {
    pub fn start(initial_payload: Option<String>) -> Self {
        let inbox = Arc::new(Mutex::new(VecDeque::new()));
        if let Some(p) = initial_payload {
            if let Ok(mut q) = inbox.lock() {
                q.push_back(p);
            }
        }
        let shutdown = Arc::new(AtomicBool::new(false));
        let mut bound_port = 0_u16;
        let mut handle = None;

        if let Ok(listener) = TcpListener::bind("127.0.0.1:0") {
            if let Ok(addr) = listener.local_addr() {
                bound_port = addr.port();
                let _ = std::fs::write(ipc_port_file(), bound_port.to_string());

                let q = inbox.clone();
                let stop = shutdown.clone();
                handle = std::thread::Builder::new()
                    .name("dyi-ipc".into())
                    .spawn(move || {
                        // Blocking accept() = 0 idle CPU wakeups/sec; woken on stop() via self-connect
                        for incoming in listener.incoming() {
                            if stop.load(Ordering::Acquire) {
                                break;
                            }
                            if let Ok(stream) = incoming {
                                let _ = stream.set_read_timeout(Some(Duration::from_millis(400)));
                                let mut reader = BufReader::new(stream).take(MAX_IPC_LINE_BYTES);
                                let mut line = String::new();
                                if reader.read_line(&mut line).is_ok() {
                                    if let Some(rest) = line.strip_prefix("OPEN\t") {
                                        let trimmed = rest.trim();
                                        if !trimmed.is_empty() {
                                            if let Ok(mut guard) = q.lock() {
                                                guard.push_back(trimmed.to_string());
                                            }
                                        }
                                        let _ = reader.into_inner().into_inner().write_all(b"OK\n");
                                    }
                                }
                            }
                        }
                    })
                    .ok();
            }
        }

        Self {
            inbox,
            shutdown,
            port: bound_port,
            worker: Mutex::new(handle),
        }
    }

    pub fn drain(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Ok(mut q) = self.inbox.lock() {
            while let Some(item) = q.pop_front() {
                out.push(item);
            }
        }
        out
    }

    pub fn stop(&self) {
        self.shutdown.store(true, Ordering::Release);
        if self.port != 0 {
            let _ = std::fs::remove_file(ipc_port_file());
            let addr = SocketAddr::from(([127, 0, 0, 1], self.port));
            let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(120));
        }
        if let Ok(mut guard) = self.worker.lock() {
            if let Some(h) = guard.take() {
                let _ = h.join();
            }
        }
    }
}
