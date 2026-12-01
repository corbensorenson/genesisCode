use std::collections::BTreeSet;

use super::*;

pub(super) fn net_http_request(payload: &Term) -> Result<Term, String> {
    let method = req_string(payload, ":method")?;
    let url = req_string(payload, ":url")?;
    let body = opt_bytes(payload, ":body")?.unwrap_or_default();
    if !url.starts_with("http://") {
        return Err("io/net::http-request currently supports `http://` urls only".to_string());
    }
    let no_scheme = &url["http://".len()..];
    let (host_port, path) = match no_scheme.split_once('/') {
        Some((hp, p)) => (hp, format!("/{}", p)),
        None => (no_scheme, "/".to_string()),
    };
    let (host, port) = match host_port.split_once(':') {
        Some((h, p)) => {
            let port = p
                .parse::<u16>()
                .map_err(|e| format!("invalid port in url `{url}`: {e}"))?;
            (h.to_string(), port)
        }
        None => (host_port.to_string(), 80u16),
    };
    let mut addrs = (host.as_str(), port)
        .to_socket_addrs()
        .map_err(|e| format!("resolve `{host}:{port}`: {e}"))?;
    let Some(addr) = addrs.next() else {
        return Err(format!("resolve `{host}:{port}` produced no addresses"));
    };
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(5))
        .map_err(|e| format!("connect `{addr}`: {e}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    let request = format!(
        "{} {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        method.to_uppercase(),
        path,
        host,
        body.len()
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("write request line+headers: {e}"))?;
    if !body.is_empty() {
        stream
            .write_all(&body)
            .map_err(|e| format!("write request body: {e}"))?;
    }
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .map_err(|e| format!("read response: {e}"))?;
    let response_src =
        String::from_utf8(response.clone()).map_err(|e| format!("response utf8: {e}"))?;
    let (head, body_src) = response_src
        .split_once("\r\n\r\n")
        .ok_or_else(|| "malformed http response".to_string())?;
    let mut lines = head.lines();
    let status_line = lines
        .next()
        .ok_or_else(|| "missing status line".to_string())?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| "missing status code".to_string())?
        .parse::<i64>()
        .map_err(|e| format!("status parse: {e}"))?;
    let headers = lines.map(|s| Term::Str(s.to_string())).collect::<Vec<_>>();
    Ok(ok_term(vec![
        (":status", Term::Int(status.into())),
        (":headers", Term::Vector(headers)),
        (":body", Term::Str(body_src.to_string())),
    ]))
}

pub(super) fn net_dns_resolve(payload: &Term) -> Result<Term, String> {
    let name = req_string(payload, ":name")?;
    let addrs = (name.as_str(), 0)
        .to_socket_addrs()
        .map_err(|e| format!("dns resolve `{name}`: {e}"))?;
    let mut uniq = BTreeSet::new();
    for addr in addrs {
        uniq.insert(addr.ip().to_string());
    }
    Ok(ok_term(vec![(
        ":addrs",
        Term::Vector(uniq.into_iter().map(Term::Str).collect()),
    )]))
}

fn parse_tcp_remote(uri: &str) -> Result<SocketAddr, String> {
    if !uri.starts_with("tcp://") {
        return Err(format!("tcp uri must start with tcp:// (got `{uri}`)"));
    }
    let rest = &uri["tcp://".len()..];
    let mut addrs = rest
        .to_socket_addrs()
        .map_err(|e| format!("resolve `{rest}`: {e}"))?;
    addrs
        .next()
        .ok_or_else(|| format!("resolve `{rest}` produced no address"))
}

pub(super) fn net_tcp_open(payload: &Term) -> Result<Term, String> {
    let remote = req_string(payload, ":remote")?;
    let addr = parse_tcp_remote(&remote)?;
    let stream =
        TcpStream::connect_timeout(&addr, Duration::from_secs(5)).map_err(|e| e.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    let local = stream.local_addr().map_err(|e| e.to_string())?;
    let stream_id = format!("tcp-{}", next_counter("net_stream")?);
    net_bridge_state()
        .lock()
        .map_err(|_| "net bridge state lock poisoned".to_string())?
        .tcp_streams
        .insert(stream_id.clone(), stream);
    Ok(ok_term(vec![
        (":stream-id", Term::Str(stream_id)),
        (":remote", Term::Str(addr.to_string())),
        (":local", Term::Str(local.to_string())),
    ]))
}

pub(super) fn parse_bound_socket_addr(uri: &str, scheme: &str) -> Result<SocketAddr, String> {
    let prefix = format!("{scheme}://");
    if !uri.starts_with(&prefix) {
        return Err(format!(
            "{scheme} uri must start with {prefix} (got `{uri}`)"
        ));
    }
    let rest = &uri[prefix.len()..];
    let mut addrs = rest
        .to_socket_addrs()
        .map_err(|e| format!("resolve `{rest}`: {e}"))?;
    addrs
        .next()
        .ok_or_else(|| format!("resolve `{rest}` produced no address"))
}

pub(super) fn net_tcp_listen(payload: &Term) -> Result<Term, String> {
    let local = req_string(payload, ":local")?;
    let addr = parse_bound_socket_addr(&local, "tcp")?;
    let listener = TcpListener::bind(addr).map_err(|e| format!("tcp bind `{addr}`: {e}"))?;
    let bound_local = listener.local_addr().map_err(|e| e.to_string())?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("tcp listener nonblocking `{addr}`: {e}"))?;
    let listener_id = format!("tcpl-{}", next_counter("net_listener")?);
    net_bridge_state()
        .lock()
        .map_err(|_| "net bridge state lock poisoned".to_string())?
        .tcp_listeners
        .insert(listener_id.clone(), listener);
    Ok(ok_term(vec![
        (":listener-id", Term::Str(listener_id)),
        (":local", Term::Str(bound_local.to_string())),
    ]))
}

pub(super) fn net_tcp_accept(payload: &Term) -> Result<Term, String> {
    let listener_id = req_string(payload, ":listener-id")?;
    let timeout_ms = opt_int(payload, ":timeout-ms")?.unwrap_or(5000);
    if timeout_ms < 0 {
        return Err("`:timeout-ms` must be >= 0".to_string());
    }
    let deadline = std::time::Instant::now()
        .checked_add(Duration::from_millis(timeout_ms as u64))
        .ok_or_else(|| "timeout overflow".to_string())?;
    let mut accepted: Option<(TcpStream, SocketAddr, SocketAddr)> = None;
    while std::time::Instant::now() <= deadline {
        let maybe_accept = {
            let guard = net_bridge_state()
                .lock()
                .map_err(|_| "net bridge state lock poisoned".to_string())?;
            let Some(listener) = guard.tcp_listeners.get(&listener_id) else {
                return Err(
                    "unknown `:listener-id`; use persistent-stdio bridge transport for listener lifecycle"
                        .to_string(),
                );
            };
            match listener.accept() {
                Ok((stream, remote)) => {
                    let local = stream.local_addr().map_err(|e| e.to_string())?;
                    Some((stream, remote, local))
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => None,
                Err(e) => return Err(format!("tcp accept `{listener_id}`: {e}")),
            }
        };
        if let Some(tuple) = maybe_accept {
            accepted = Some(tuple);
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let Some((stream, remote, local)) = accepted else {
        return Ok(ok_term(vec![
            (":accepted", Term::Bool(false)),
            (":eof", Term::Bool(false)),
        ]));
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    let stream_id = format!("tcp-{}", next_counter("net_stream")?);
    net_bridge_state()
        .lock()
        .map_err(|_| "net bridge state lock poisoned".to_string())?
        .tcp_streams
        .insert(stream_id.clone(), stream);
    Ok(ok_term(vec![
        (":accepted", Term::Bool(true)),
        (":stream-id", Term::Str(stream_id)),
        (":remote", Term::Str(remote.to_string())),
        (":local", Term::Str(local.to_string())),
    ]))
}

pub(super) fn net_tcp_send(payload: &Term) -> Result<Term, String> {
    let stream_id = req_string(payload, ":stream-id")?;
    let data = req_bytes(payload, ":data")?;
    let sent = {
        let mut guard = net_bridge_state()
            .lock()
            .map_err(|_| "net bridge state lock poisoned".to_string())?;
        let Some(stream) = guard.tcp_streams.get_mut(&stream_id) else {
            return Err(
                "unknown `:stream-id`; use persistent-stdio bridge transport for stream lifecycle"
                    .to_string(),
            );
        };
        stream
            .write(&data)
            .map_err(|e| format!("tcp send `{stream_id}`: {e}"))?
    };
    Ok(ok_term(vec![(
        ":sent-bytes",
        Term::Int((sent as i64).into()),
    )]))
}

pub(super) fn net_tcp_recv(payload: &Term) -> Result<Term, String> {
    let stream_id = req_string(payload, ":stream-id")?;
    let max_bytes = opt_int(payload, ":max-bytes")?.unwrap_or(65536);
    if max_bytes <= 0 {
        return Err("`:max-bytes` must be > 0".to_string());
    }
    let timeout_ms = opt_int(payload, ":timeout-ms")?.unwrap_or(1000);
    if timeout_ms < 0 {
        return Err("`:timeout-ms` must be >= 0".to_string());
    }
    let mut buf = vec![0u8; max_bytes as usize];
    let (read_n, eof) = {
        let mut guard = net_bridge_state()
            .lock()
            .map_err(|_| "net bridge state lock poisoned".to_string())?;
        let Some(stream) = guard.tcp_streams.get_mut(&stream_id) else {
            return Err(
                "unknown `:stream-id`; use persistent-stdio bridge transport for stream lifecycle"
                    .to_string(),
            );
        };
        stream
            .set_read_timeout(Some(Duration::from_millis(timeout_ms as u64)))
            .map_err(|e| format!("tcp recv timeout `{stream_id}`: {e}"))?;
        match stream.read(&mut buf) {
            Ok(0) => (0usize, true),
            Ok(n) => (n, false),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                (0usize, false)
            }
            Err(e) => return Err(format!("tcp recv `{stream_id}`: {e}")),
        }
    };
    buf.truncate(read_n);
    Ok(ok_term(vec![
        (":data", Term::Bytes(buf.into())),
        (":eof", Term::Bool(eof)),
    ]))
}

pub(super) fn net_tcp_close(payload: &Term) -> Result<Term, HostBridgeFailure> {
    let stream_id = req_string(payload, ":stream-id")?;
    let stream = net_bridge_state()
        .lock()
        .map_err(|_| "net bridge state lock poisoned".to_string())?
        .tcp_streams
        .remove(&stream_id);
    if let Some(stream) = stream {
        checked_net_cleanup(
            NetCleanupFault::TcpShutdown,
            shutdown_net_stream(&stream)
                .map_err(|error| format!("tcp close `{stream_id}` shutdown: {error}")),
        )
        .map_err(|error| HostBridgeFailure::net_cleanup(error, None))?;
    }
    Ok(ok_term(vec![(":closed", Term::Bool(true))]))
}

pub(super) fn net_udp_bind(payload: &Term) -> Result<Term, String> {
    let local = req_string(payload, ":local")?;
    let addr = parse_bound_socket_addr(&local, "udp")?;
    let socket = UdpSocket::bind(addr).map_err(|e| format!("udp bind `{addr}`: {e}"))?;
    let bound_local = socket.local_addr().map_err(|e| e.to_string())?;
    let socket_id = format!("udp-{}", next_counter("net_udp_socket")?);
    net_bridge_state()
        .lock()
        .map_err(|_| "net bridge state lock poisoned".to_string())?
        .udp_sockets
        .insert(socket_id.clone(), socket);
    Ok(ok_term(vec![
        (":socket-id", Term::Str(socket_id)),
        (":local", Term::Str(bound_local.to_string())),
    ]))
}

fn parse_udp_remote(uri: &str) -> Result<SocketAddr, String> {
    parse_bound_socket_addr(uri, "udp")
}

pub(super) fn net_udp_send(payload: &Term) -> Result<Term, String> {
    let socket_id = req_string(payload, ":socket-id")?;
    let remote = req_string(payload, ":remote")?;
    let remote_addr = parse_udp_remote(&remote)?;
    let data = req_bytes(payload, ":data")?;
    let sent = {
        let mut guard = net_bridge_state()
            .lock()
            .map_err(|_| "net bridge state lock poisoned".to_string())?;
        let Some(socket) = guard.udp_sockets.get_mut(&socket_id) else {
            return Err(
                "unknown `:socket-id`; use persistent-stdio bridge transport for socket lifecycle"
                    .to_string(),
            );
        };
        socket
            .send_to(&data, remote_addr)
            .map_err(|e| format!("udp send `{socket_id}`: {e}"))?
    };
    Ok(ok_term(vec![(
        ":sent-bytes",
        Term::Int((sent as i64).into()),
    )]))
}

pub(super) fn net_udp_recv(payload: &Term) -> Result<Term, String> {
    let socket_id = req_string(payload, ":socket-id")?;
    let max_bytes = opt_int(payload, ":max-bytes")?.unwrap_or(65536);
    if max_bytes <= 0 {
        return Err("`:max-bytes` must be > 0".to_string());
    }
    let timeout_ms = opt_int(payload, ":timeout-ms")?.unwrap_or(1000);
    if timeout_ms < 0 {
        return Err("`:timeout-ms` must be >= 0".to_string());
    }
    let mut buf = vec![0u8; max_bytes as usize];
    let recv_res = {
        let mut guard = net_bridge_state()
            .lock()
            .map_err(|_| "net bridge state lock poisoned".to_string())?;
        let Some(socket) = guard.udp_sockets.get_mut(&socket_id) else {
            return Err(
                "unknown `:socket-id`; use persistent-stdio bridge transport for socket lifecycle"
                    .to_string(),
            );
        };
        socket
            .set_read_timeout(Some(Duration::from_millis(timeout_ms as u64)))
            .map_err(|e| format!("udp recv timeout `{socket_id}`: {e}"))?;
        socket.recv_from(&mut buf)
    };
    match recv_res {
        Ok((n, from)) => {
            buf.truncate(n);
            Ok(ok_term(vec![
                (":data", Term::Bytes(buf.into())),
                (":from", Term::Str(from.to_string())),
            ]))
        }
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) =>
        {
            Ok(ok_term(vec![
                (":data", Term::Bytes(Vec::<u8>::new().into())),
                (":from", Term::Nil),
            ]))
        }
        Err(e) => Err(format!("udp recv `{socket_id}`: {e}")),
    }
}

pub(super) fn net_udp_close(payload: &Term) -> Result<Term, String> {
    let socket_id = req_string(payload, ":socket-id")?;
    net_bridge_state()
        .lock()
        .map_err(|_| "net bridge state lock poisoned".to_string())?
        .udp_sockets
        .remove(&socket_id);
    Ok(ok_term(vec![(":closed", Term::Bool(true))]))
}
