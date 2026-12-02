use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use base64ct::{Base64, Encoding};
#[cfg(not(target_os = "wasi"))]
use fs2::FileExt;
use gc_coreform::{Term, TermOrdKey, parse_term, print_term};
use num_traits::cast::ToPrimitive;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Serialize, Deserialize, Default)]
struct ProcessRecord {
    #[serde(default)]
    exit: Option<i64>,
    #[serde(default)]
    stdout: String,
    #[serde(default)]
    stderr: String,
    #[serde(default)]
    killed: bool,
    #[serde(default)]
    stdin_writes: Vec<String>,
    #[serde(default)]
    child_pid: Option<u32>,
    #[serde(default)]
    supervisor_pid: Option<u32>,
    #[serde(default)]
    stdin_fifo: Option<String>,
    #[serde(default)]
    stdout_path: Option<String>,
    #[serde(default)]
    stderr_path: Option<String>,
    #[serde(default)]
    exit_path: Option<String>,
    #[serde(default)]
    pid_path: Option<String>,
}

#[derive(Default)]
struct NetBridgeState {
    tcp_streams: BTreeMap<String, TcpStream>,
    tcp_listeners: BTreeMap<String, TcpListener>,
    udp_sockets: BTreeMap<String, UdpSocket>,
    http_listeners: BTreeMap<String, TcpListener>,
    http_listener_by_local: BTreeMap<String, String>,
    http_requests: BTreeMap<String, HttpPendingRequest>,
    ws_streams: BTreeMap<String, Arc<Mutex<WsStream>>>,
}

struct HttpPendingRequest {
    listener_id: String,
    stream: TcpStream,
    headers: Vec<String>,
}

struct WsStream {
    stream: TcpStream,
    mask_outgoing: bool,
}

#[derive(Debug)]
struct HostBridgeFailure {
    code: &'static str,
    message: String,
    prior_error: Option<String>,
}

impl HostBridgeFailure {
    fn dispatch(message: String) -> Self {
        Self {
            code: "bridge/dispatch",
            message,
            prior_error: None,
        }
    }

    fn net_cleanup(message: String, prior_error: Option<String>) -> Self {
        Self {
            code: "net/cleanup",
            message,
            prior_error,
        }
    }
}

impl From<String> for HostBridgeFailure {
    fn from(message: String) -> Self {
        Self::dispatch(message)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NetCleanupFault {
    TcpShutdown,
    HttpWrite,
    HttpFlush,
    HttpShutdown,
    WsCloseFrame,
    WsShutdown,
    #[cfg(test)]
    HttpAll,
    #[cfg(test)]
    WsAll,
}

#[cfg(test)]
std::thread_local! {
    static NET_CLEANUP_FAULT: std::cell::Cell<Option<NetCleanupFault>> =
        const { std::cell::Cell::new(None) };
}

fn checked_net_cleanup(
    #[cfg_attr(not(test), allow(unused_variables))] fault: NetCleanupFault,
    result: Result<(), String>,
) -> Result<(), String> {
    #[cfg(test)]
    if result.is_ok()
        && NET_CLEANUP_FAULT.get().is_some_and(|active| {
            active == fault
                || matches!(
                    (active, fault),
                    (
                        NetCleanupFault::HttpAll,
                        NetCleanupFault::HttpWrite
                            | NetCleanupFault::HttpFlush
                            | NetCleanupFault::HttpShutdown
                    ) | (
                        NetCleanupFault::WsAll,
                        NetCleanupFault::WsCloseFrame | NetCleanupFault::WsShutdown
                    )
                )
        })
    {
        return Err(format!("injected network cleanup failure at {fault:?}"));
    }
    result
}

fn combine_net_cleanup_results(
    context: &str,
    results: impl IntoIterator<Item = Result<(), String>>,
) -> Result<(), String> {
    let failures = results
        .into_iter()
        .filter_map(Result::err)
        .collect::<Vec<_>>();
    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!("{context}: {}", failures.join("; ")))
    }
}

fn finish_net_operation_with_cleanup(
    context: &str,
    operation: Result<(), String>,
    cleanup: impl IntoIterator<Item = Result<(), String>>,
) -> Result<(), HostBridgeFailure> {
    match (operation, combine_net_cleanup_results(context, cleanup)) {
        (Ok(()), Ok(())) => Ok(()),
        (Ok(()), Err(cleanup)) => Err(HostBridgeFailure::net_cleanup(cleanup, None)),
        (Err(operation), Ok(())) => Err(HostBridgeFailure::dispatch(operation)),
        (Err(operation), Err(cleanup)) => {
            Err(HostBridgeFailure::net_cleanup(cleanup, Some(operation)))
        }
    }
}

fn shutdown_net_stream(stream: &TcpStream) -> Result<(), String> {
    match stream.shutdown(Shutdown::Both) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotConnected => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

#[cfg(test)]
fn with_net_cleanup_fault_for_tests<T>(fault: NetCleanupFault, operation: impl FnOnce() -> T) -> T {
    struct ResetFault(Option<NetCleanupFault>);

    impl Drop for ResetFault {
        fn drop(&mut self) {
            NET_CLEANUP_FAULT.set(self.0);
        }
    }

    let previous = NET_CLEANUP_FAULT.replace(Some(fault));
    let _reset = ResetFault(previous);
    operation()
}

fn net_bridge_state() -> &'static Mutex<NetBridgeState> {
    static STATE: OnceLock<Mutex<NetBridgeState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(NetBridgeState::default()))
}

#[path = "host_bridge_runtime_net_http_ws.rs"]
mod net_http_ws;
use net_http_ws::*;
#[path = "host_bridge_runtime_host_abi.rs"]
mod host_abi;
use host_abi::*;
mod network;
use network::*;
mod database;
use database::*;
mod process;
use process::*;
mod crypto;
use crypto::*;

pub(crate) fn maybe_run_host_bridge_mode() -> Option<std::process::ExitCode> {
    let op = std::env::var("GENESIS_HOST_BRIDGE_OP").ok()?;
    let transport = std::env::var("GENESIS_HOST_BRIDGE_TRANSPORT").unwrap_or_default();
    let persistent = transport.trim() == "persistent-stdio";
    let code = if persistent {
        run_persistent(&op)
    } else {
        run_single(&op)
    };
    Some(std::process::ExitCode::from(code))
}

fn run_single(op: &str) -> u8 {
    let mut stdin = std::io::stdin().lock();
    let mut stdout = std::io::stdout().lock();
    let payload = match read_framed_term(&mut stdin) {
        Ok(Some(payload)) => payload,
        Ok(None) => return 0,
        Err(err) => {
            let _ = write_framed_term(&mut stdout, &error_term("bridge/frame-read", &err));
            return 0;
        }
    };
    let response = dispatch_host_bridge(op, &payload);
    let _ = write_framed_term(&mut stdout, &response);
    0
}

fn run_persistent(op: &str) -> u8 {
    let mut stdin = BufReader::new(std::io::stdin().lock());
    let mut stdout = std::io::stdout().lock();
    loop {
        match read_framed_term(&mut stdin) {
            Ok(Some(payload)) => {
                let response = dispatch_host_bridge(op, &payload);
                if write_framed_term(&mut stdout, &response).is_err() {
                    return 0;
                }
            }
            Ok(None) => return 0,
            Err(err) => {
                let _ = write_framed_term(&mut stdout, &error_term("bridge/frame-read", &err));
                return 0;
            }
        }
    }
}

fn read_framed_term<R: BufRead>(reader: &mut R) -> Result<Option<Term>, String> {
    let mut header = String::new();
    let n = reader.read_line(&mut header).map_err(|e| e.to_string())?;
    if n == 0 {
        return Ok(None);
    }
    let len = header
        .trim()
        .parse::<usize>()
        .map_err(|e| format!("invalid frame header `{}`: {e}", header.trim()))?;
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body).map_err(|e| e.to_string())?;
    let src = String::from_utf8(body).map_err(|e| format!("frame body utf8: {e}"))?;
    let parsed = parse_term(&src).map_err(|e| format!("frame term parse: {e}"))?;
    Ok(Some(parsed))
}

fn write_framed_term<W: Write>(writer: &mut W, term: &Term) -> Result<(), String> {
    let src = print_term(term);
    write!(writer, "{}\n{}", src.len(), src).map_err(|e| e.to_string())?;
    writer.flush().map_err(|e| e.to_string())
}

fn dispatch_host_bridge(op: &str, payload: &Term) -> Term {
    let lifecycle_result = match op {
        "io/net::tcp-close" => Some(net_tcp_close(payload)),
        "io/net::http-respond" => Some(net_http_respond(payload)),
        "io/net::ws-close" => Some(net_ws_close(payload)),
        _ => None,
    };
    if let Some(result) = lifecycle_result {
        return match result {
            Ok(term) => term,
            Err(failure) => host_bridge_failure_term(failure),
        };
    }
    match dispatch_host_bridge_impl(op, payload) {
        Ok(term) => term,
        Err(err) => error_term("bridge/dispatch", &err),
    }
}

fn dispatch_host_bridge_impl(op: &str, payload: &Term) -> Result<Term, String> {
    match op {
        "io/net::http-request" => net_http_request(payload),
        "io/net::dns-resolve" => net_dns_resolve(payload),
        "io/net::tcp-listen" => net_tcp_listen(payload),
        "io/net::tcp-accept" => net_tcp_accept(payload),
        "io/net::tcp-open" => net_tcp_open(payload),
        "io/net::tcp-send" => net_tcp_send(payload),
        "io/net::tcp-recv" => net_tcp_recv(payload),
        "io/net::udp-bind" => net_udp_bind(payload),
        "io/net::udp-send" => net_udp_send(payload),
        "io/net::udp-recv" => net_udp_recv(payload),
        "io/net::udp-close" => net_udp_close(payload),
        "io/net::http-listen" => net_http_listen(payload),
        "io/net::ws-accept" => net_ws_accept(payload),
        "io/net::ws-open" => net_ws_open(payload),
        "io/net::ws-send" => net_ws_send(payload),
        "io/net::ws-recv" => net_ws_recv(payload),
        "io/db::connect" => db_connect(payload),
        "io/db::tx-begin" => db_tx_begin(payload),
        "io/db::tx-commit" | "io/db::tx-rollback" => db_tx_finish(op, payload),
        "io/db::query" => db_query(payload),
        "io/db::exec" => db_exec(payload),
        "io/db::kv-open" => db_kv_open(payload),
        "io/db::kv-get" => db_kv_get(payload),
        "io/db::kv-put" => db_kv_put(payload),
        "io/db::kv-delete" => db_kv_delete(payload),
        "sys/process::exec" => process_exec(payload),
        "sys/process::spawn" => process_spawn(payload),
        "sys/process::wait" => process_wait(payload),
        "sys/process::kill" => process_kill(payload),
        "sys/process::stdout-read" => process_read_stream(payload, true),
        "sys/process::stderr-read" => process_read_stream(payload, false),
        "sys/process::stdin-write" => process_stdin_write(payload),
        "core/crypto::hash" => crypto_hash(payload),
        "core/crypto::sign" => crypto_sign(payload),
        "core/crypto::verify" => crypto_verify(payload),
        "core/crypto::kdf" => crypto_kdf(payload),
        "core/crypto::aead-seal" => crypto_aead_seal(payload),
        "core/crypto::aead-open" => crypto_aead_open(payload),
        "host/plugin::command" | "editor/plugin::command" => plugin_command(op, payload),
        "host/ffi::call" => ffi_call(payload),
        "host/ffi::buffer-pin" => ffi_buffer_pin(payload),
        "host/ffi::buffer-unpin" => ffi_buffer_unpin(payload),
        other => Err(format!("unsupported bridge op `{other}`")),
    }
}

fn map_key(key: &str) -> TermOrdKey {
    TermOrdKey(Term::symbol(key))
}

fn as_map(payload: &Term) -> Result<&BTreeMap<TermOrdKey, Term>, String> {
    match payload {
        Term::Map(mm) => Ok(mm),
        _ => Err("payload must be a map".to_string()),
    }
}

fn req_string(payload: &Term, key: &str) -> Result<String, String> {
    let mm = as_map(payload)?;
    let Some(value) = mm.get(&map_key(key)) else {
        return Err(format!("missing `{key}`"));
    };
    match value {
        Term::Str(s) | Term::Symbol(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Err(format!("`{key}` must not be empty"))
            } else {
                Ok(trimmed.to_string())
            }
        }
        _ => Err(format!("`{key}` must be string|symbol")),
    }
}

fn req_int(payload: &Term, key: &str) -> Result<i64, String> {
    let mm = as_map(payload)?;
    let Some(value) = mm.get(&map_key(key)) else {
        return Err(format!("missing `{key}`"));
    };
    let Term::Int(value) = value else {
        return Err(format!("`{key}` must be int"));
    };
    value
        .to_i64()
        .ok_or_else(|| format!("`{key}` exceeds i64 range"))
}

fn opt_int(payload: &Term, key: &str) -> Result<Option<i64>, String> {
    let mm = as_map(payload)?;
    let Some(value) = mm.get(&map_key(key)) else {
        return Ok(None);
    };
    match value {
        Term::Nil => Ok(None),
        Term::Int(value) => value
            .to_i64()
            .ok_or_else(|| format!("`{key}` exceeds i64 range"))
            .map(Some),
        _ => Err(format!("`{key}` must be int")),
    }
}

fn req_bytes(payload: &Term, key: &str) -> Result<Vec<u8>, String> {
    let mm = as_map(payload)?;
    let Some(value) = mm.get(&map_key(key)) else {
        return Err(format!("missing `{key}`"));
    };
    match value {
        Term::Bytes(bytes) => Ok(bytes.to_vec()),
        Term::Str(s) => Ok(s.as_bytes().to_vec()),
        _ => Err(format!("`{key}` must be bytes|string")),
    }
}

fn opt_bytes(payload: &Term, key: &str) -> Result<Option<Vec<u8>>, String> {
    let mm = as_map(payload)?;
    let Some(value) = mm.get(&map_key(key)) else {
        return Ok(None);
    };
    match value {
        Term::Nil => Ok(None),
        Term::Bytes(bytes) => Ok(Some(bytes.to_vec())),
        Term::Str(s) => Ok(Some(s.as_bytes().to_vec())),
        _ => Err(format!("`{key}` must be bytes|string")),
    }
}

fn state_root() -> Result<PathBuf, String> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let root = cwd
        .join(".genesis")
        .join("runtime")
        .join("backend")
        .join("state");
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    Ok(root)
}

struct CounterLock {
    #[cfg(not(target_os = "wasi"))]
    file: std::fs::File,
    marker_file: Option<std::fs::File>,
    marker_path: PathBuf,
}

impl CounterLock {
    fn acquire(path: &Path) -> Result<Self, String> {
        #[cfg(not(target_os = "wasi"))]
        {
            let file = std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(path)
                .map_err(|e| e.to_string())?;
            file.lock_exclusive().map_err(|e| e.to_string())?;
            let (marker_path, marker_file) = acquire_counter_marker(path)?;
            Ok(Self {
                file,
                marker_file: Some(marker_file),
                marker_path,
            })
        }

        #[cfg(target_os = "wasi")]
        {
            let (marker_path, marker_file) = acquire_counter_marker(path)?;
            Ok(Self {
                marker_file: Some(marker_file),
                marker_path,
            })
        }
    }
}

fn acquire_counter_marker(path: &Path) -> Result<(PathBuf, std::fs::File), String> {
    let mut marker_name = path.as_os_str().to_os_string();
    marker_name.push(".exclusive");
    let marker_path = PathBuf::from(marker_name);
    const RETRIES: u32 = 1_000;
    for _ in 0..RETRIES {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&marker_path)
        {
            Ok(file) => return Ok((marker_path, file)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(err) => return Err(err.to_string()),
        }
    }
    Err(format!("counter lock busy: {}", path.display()))
}

impl Drop for CounterLock {
    fn drop(&mut self) {
        drop(self.marker_file.take());
        let _ = std::fs::remove_file(&self.marker_path);

        #[cfg(not(target_os = "wasi"))]
        {
            let _ = FileExt::unlock(&self.file);
        }
    }
}

fn next_counter(name: &str) -> Result<u64, String> {
    let root = state_root()?;
    let counter_dir = root.join("counters");
    std::fs::create_dir_all(&counter_dir).map_err(|e| e.to_string())?;
    let _lock = CounterLock::acquire(&counter_dir.join(format!("{name}.lock")))?;
    let path = counter_dir.join(format!("{name}.txt"));
    let current = match std::fs::read_to_string(&path) {
        Ok(src) => src.trim().parse::<u64>().unwrap_or(0),
        Err(_) => 0,
    };
    let next = current.saturating_add(1);
    std::fs::write(&path, format!("{next}\n")).map_err(|e| e.to_string())?;
    Ok(next)
}

fn ok_term(fields: Vec<(&str, Term)>) -> Term {
    let mut mm = BTreeMap::new();
    mm.insert(map_key(":ok"), Term::Bool(true));
    mm.insert(
        map_key(":backend"),
        Term::Str("first-party-backend-bridge".to_string()),
    );
    for (k, v) in fields {
        mm.insert(map_key(k), v);
    }
    Term::Map(mm)
}

fn error_term(code: &str, message: &str) -> Term {
    let mut err = BTreeMap::new();
    err.insert(map_key(":code"), Term::Str(code.to_string()));
    err.insert(map_key(":message"), Term::Str(message.to_string()));
    let mut top = BTreeMap::new();
    top.insert(map_key(":ok"), Term::Bool(false));
    top.insert(map_key(":error"), Term::Map(err));
    Term::Map(top)
}

fn host_bridge_failure_term(failure: HostBridgeFailure) -> Term {
    let mut err = BTreeMap::new();
    err.insert(map_key(":code"), Term::Str(failure.code.to_string()));
    err.insert(map_key(":message"), Term::Str(failure.message));
    if let Some(prior_error) = failure.prior_error {
        err.insert(map_key(":prior-error"), Term::Str(prior_error));
    }
    let mut top = BTreeMap::new();
    top.insert(map_key(":ok"), Term::Bool(false));
    top.insert(map_key(":error"), Term::Map(err));
    Term::Map(top)
}

#[cfg(test)]
#[path = "host_bridge_runtime_tests.rs"]
mod tests;
