//! A short-lived, loopback-only HTTP transport for native URL sources.
//!
//! libmpv URL sources receive the original URL through this proxy so arbitrary
//! request headers can be attached. It authenticates local callers with a random
//! path token. Redirects are resolved internally; credentials are scoped to
//! the current origin and never exposed to the local player.

use super::super::protocol::{self, HttpHeaders};
#[cfg(test)]
use reqwest::header::CONTENT_LENGTH;
use reqwest::header::{
    HeaderMap, HeaderName, HeaderValue, ACCEPT_ENCODING, AUTHORIZATION, CACHE_CONTROL,
    CONTENT_RANGE, CONTENT_TYPE, DATE, ETAG, EXPIRES, LAST_MODIFIED, LOCATION, RANGE, USER_AGENT,
};
use reqwest::{redirect::Policy, Client, Method, StatusCode};
use std::net::TcpListener as StdTcpListener;
#[cfg(test)]
use std::net::TcpStream as StdTcpStream;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::thread;
#[cfg(test)]
use std::thread::JoinHandle;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Semaphore};
use tokio::time::timeout;
use url::Url;

const MAX_CONNECTIONS: usize = 8;
const MAX_REQUEST_HEADERS: usize = 64;
const MAX_REQUEST_HEADER_BYTES: usize = 32 * 1024;
const MAX_REDIRECTS: usize = 10;
const CLIENT_HEADER_TIMEOUT: Duration = Duration::from_secs(10);
// TorrServer can need substantially more time to acquire initial pieces.
const UPSTREAM_HEADER_TIMEOUT: Duration = Duration::from_secs(120);
const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(120);
const CLIENT_WRITE_TIMEOUT: Duration = Duration::from_secs(30);
const STARTUP_TIMEOUT: Duration = Duration::from_secs(5);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);

pub struct HeaderProxy {
    url: String,
    stop: Option<watch::Sender<bool>>,
    done: Option<Receiver<()>>,
}

impl HeaderProxy {
    pub fn start(upstream: Url, headers: &HttpHeaders) -> Result<Self, String> {
        if !matches!(upstream.scheme(), "http" | "https") {
            return Err("ERR_PLAY_HEADERS: the header proxy only supports HTTP(S) URLs".into());
        }
        if upstream.host_str().is_none()
            || !upstream.username().is_empty()
            || upstream.password().is_some()
        {
            return Err("ERR_PLAY_HEADERS: the header proxy requires a credential-free URL".into());
        }
        if headers.is_empty() {
            return Err("ERR_PLAY_HEADERS: the header proxy requires at least one header".into());
        }
        let headers = header_map(headers)?;
        let client = Client::builder()
            .redirect(Policy::none())
            .no_proxy()
            .connect_timeout(Duration::from_secs(8))
            .tcp_keepalive(Duration::from_secs(15))
            .build()
            .map_err(|error| format!("ERR_PLAY_HEADERS: cannot create HTTP transport: {error}"))?;
        let listener = StdTcpListener::bind("127.0.0.1:0")
            .map_err(|error| format!("ERR_PLAY_HEADERS: cannot bind loopback proxy: {error}"))?;
        listener.set_nonblocking(true).map_err(|error| {
            format!("ERR_PLAY_HEADERS: cannot configure loopback proxy: {error}")
        })?;
        let port = listener
            .local_addr()
            .map_err(|error| {
                format!("ERR_PLAY_HEADERS: cannot read loopback proxy address: {error}")
            })?
            .port();
        let token = random_token()?;
        let url = format!("http://127.0.0.1:{port}/{token}/media");
        let host = format!("127.0.0.1:{port}");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| format!("ERR_PLAY_HEADERS: cannot start proxy runtime: {error}"))?;
        let state = Arc::new(ProxyState {
            client,
            upstream,
            headers,
            token,
            host,
            connections: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
        });
        let (stop, mut stopped) = watch::channel(false);
        let (ready_tx, ready_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let thread_ready_tx = ready_tx.clone();
        let join = thread::Builder::new()
            .name("lampa-native-player-header-proxy".into())
            .spawn(move || {
                let result = (|| -> Result<(), String> {
                    let listener = {
                        let _entered = runtime.enter();
                        TcpListener::from_std(listener)
                            .map_err(|error| format!("cannot register loopback proxy: {error}"))?
                    };
                    thread_ready_tx
                        .send(Ok(()))
                        .map_err(|_| "native player stopped during proxy startup".to_string())?;
                    runtime.block_on(serve(listener, Arc::clone(&state), &mut stopped));
                    drop(runtime);
                    Ok(())
                })();
                drop(state);
                let _ = done_tx.send(());
                if let Err(error) = result {
                    let _ = ready_tx.send(Err(error.clone()));
                    tracing::warn!(%error, "native player header proxy stopped");
                }
            })
            .map_err(|error| format!("ERR_PLAY_HEADERS: cannot start proxy thread: {error}"))?;
        match ready_rx.recv_timeout(STARTUP_TIMEOUT) {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                drop(join);
                let _ = stop.send(true);
                let _ = done_rx.recv_timeout(SHUTDOWN_TIMEOUT);
                return Err(error);
            }
            Err(RecvTimeoutError::Timeout) => {
                drop(join);
                let _ = stop.send(true);
                let _ = done_rx.recv_timeout(SHUTDOWN_TIMEOUT);
                return Err("ERR_PLAY_HEADERS: loopback proxy startup timed out".into());
            }
            Err(RecvTimeoutError::Disconnected) => {
                drop(join);
                let _ = stop.send(true);
                let _ = done_rx.recv_timeout(SHUTDOWN_TIMEOUT);
                return Err("ERR_PLAY_HEADERS: loopback proxy stopped during startup".into());
            }
        }
        drop(join);
        Ok(Self {
            url,
            stop: Some(stop),
            done: Some(done_rx),
        })
    }

    pub fn url(&self) -> &str {
        &self.url
    }
}

impl Drop for HeaderProxy {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(true);
        }
        if let Some(done) = self.done.take() {
            if done.recv_timeout(SHUTDOWN_TIMEOUT).is_err() {
                tracing::warn!("native player header proxy shutdown timed out");
            }
        }
    }
}

struct ProxyState {
    client: Client,
    upstream: Url,
    headers: HeaderMap,
    token: String,
    host: String,
    connections: Arc<Semaphore>,
}

// reqwest's request builder decodes URL userinfo, removes it from the URL,
// and creates Basic authorization. Resolve each hop ourselves so no custom
// header (including arbitrary API keys) crosses an origin boundary.
async fn upstream_response(
    state: &ProxyState,
    local: &LocalRequest,
) -> Result<reqwest::Response, RequestError> {
    let mut url = state.upstream.clone();
    let mut headers = state.headers.clone();
    for hop in 0..=MAX_REDIRECTS {
        let explicit_auth = !url.username().is_empty() || url.password().is_some();
        if explicit_auth {
            headers.remove(AUTHORIZATION);
        }
        let mut request = state
            .client
            .request(
                if local.head {
                    Method::HEAD
                } else {
                    Method::GET
                },
                url.clone(),
            )
            .build()
            .map_err(|_| RequestError::new(502, "Bad Gateway"))?;
        if explicit_auth {
            if !request.url().username().is_empty() || request.url().password().is_some() {
                return Err(RequestError::new(502, "Bad Gateway"));
            }
            let auth = request
                .headers()
                .get(AUTHORIZATION)
                .cloned()
                .ok_or_else(|| RequestError::new(502, "Bad Gateway"))?;
            headers.insert(AUTHORIZATION, auth);
        }
        request.headers_mut().extend(headers.clone());
        request
            .headers_mut()
            .insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
        if !request.headers().contains_key(USER_AGENT) {
            request.headers_mut().insert(
                USER_AGENT,
                HeaderValue::from_static("LampaDesktopNativePlayer/1.0"),
            );
        }
        for (name, value) in [
            (RANGE, &local.range),
            (reqwest::header::IF_RANGE, &local.if_range),
        ] {
            if let Some(value) = value {
                request.headers_mut().insert(
                    name,
                    HeaderValue::from_str(value)
                        .map_err(|_| RequestError::new(400, "Bad Request"))?,
                );
            }
        }
        let response = state.client.execute(request).await.map_err(|error| {
            tracing::warn!(
                connect = error.is_connect(),
                timeout = error.is_timeout(),
                "native media upstream request failed"
            );
            RequestError::new(502, "Bad Gateway")
        })?;
        let status = response.status();
        if !matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
            return Ok(response);
        }
        let next = response
            .headers()
            .get(LOCATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| response.url().join(v).ok())
            .ok_or_else(|| RequestError::new(502, "Bad Gateway"))?;
        if hop == MAX_REDIRECTS
            || !matches!(next.scheme(), "http" | "https")
            || next.host_str().is_none()
            || (url.scheme() == "https" && next.scheme() != "https")
        {
            return Err(RequestError::new(502, "Bad Gateway"));
        }
        let changed = next.origin() != url.origin();
        if changed {
            let ua = headers.get(USER_AGENT).cloned();
            headers.clear();
            if let Some(ua) = ua {
                headers.insert(USER_AGENT, ua);
            }
        }
        // Never send redirect-provided credentials over cleartext except to
        // loopback (local TorrServer and regression fixtures).
        if (!next.username().is_empty() || next.password().is_some())
            && next.scheme() != "https"
            && !matches!(next.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
        {
            return Err(RequestError::new(502, "Bad Gateway"));
        }
        tracing::debug!(
            status = status.as_u16(),
            cross_origin = changed,
            "native media redirect"
        );
        url = next;
    }
    Err(RequestError::new(502, "Bad Gateway"))
}

async fn serve(listener: TcpListener, state: Arc<ProxyState>, stopped: &mut watch::Receiver<bool>) {
    loop {
        tokio::select! {
            changed = stopped.changed() => {
                if changed.is_err() || *stopped.borrow() {
                    break;
                }
            }
            accepted = listener.accept() => {
                let Ok((socket, _)) = accepted else {
                    break;
                };
                let Ok(permit) = Arc::clone(&state.connections).try_acquire_owned() else {
                    continue;
                };
                let state = Arc::clone(&state);
                tokio::spawn(async move {
                    let _permit = permit;
                    if let Err(error) = handle_connection(socket, state).await {
                        tracing::debug!(status = error.status, "native player proxy rejected a request");
                    }
                });
            }
        }
    }
}

#[derive(Debug)]
struct RequestError {
    status: u16,
    message: &'static str,
}

impl RequestError {
    fn new(status: u16, message: &'static str) -> Self {
        Self { status, message }
    }
}

#[derive(Debug)]
struct LocalRequest {
    head: bool,
    range: Option<String>,
    if_range: Option<String>,
}

async fn handle_connection(
    mut socket: TcpStream,
    state: Arc<ProxyState>,
) -> Result<(), RequestError> {
    let request = match timeout(
        CLIENT_HEADER_TIMEOUT,
        read_request(&mut socket, &state.token, &state.host),
    )
    .await
    {
        Ok(Ok(request)) => request,
        Ok(Err(error)) => {
            let _ = write_error(&mut socket, error.status, error.message, false).await;
            return Err(error);
        }
        Err(_) => {
            let error = RequestError::new(408, "Request Timeout");
            let _ = write_error(&mut socket, error.status, error.message, false).await;
            return Err(error);
        }
    };
    let head_only = request.head;
    let response = match timeout(UPSTREAM_HEADER_TIMEOUT, upstream_response(&state, &request)).await
    {
        Ok(Ok(response)) => response,
        Ok(Err(error)) => {
            let _ = write_error(&mut socket, error.status, error.message, head_only).await;
            return Err(error);
        }
        Err(_) => {
            let error = RequestError::new(504, "Gateway Timeout");
            let _ = write_error(&mut socket, error.status, error.message, head_only).await;
            return Err(error);
        }
    };
    let status = response.status();
    tracing::debug!(status = status.as_u16(), "native media upstream response");
    let bodyless = head_only
        || status == StatusCode::NO_CONTENT
        || status == StatusCode::NOT_MODIFIED
        || status.is_informational();
    // The response is streamed in bounded chunks with socket backpressure;
    // do not reject large remuxes on the basis of their file size.
    let length = response.content_length();
    let chunked = !bodyless && length.is_none();
    let head = response_head(status, &response.headers(), length, chunked);
    if let Err(error) = write_all(&mut socket, head.as_bytes()).await {
        return Err(error);
    }
    if bodyless {
        return Ok(());
    }

    let mut response = response;
    loop {
        let chunk = match timeout(STREAM_IDLE_TIMEOUT, response.chunk()).await {
            Ok(Ok(Some(chunk))) => chunk,
            Ok(Err(_)) | Err(_) => return Err(RequestError::new(502, "Bad Gateway")),
            Ok(Ok(None)) => break,
        };
        if chunked {
            let prefix = format!("{:X}\r\n", chunk.len());
            write_all(&mut socket, prefix.as_bytes()).await?;
        }
        write_all(&mut socket, &chunk).await?;
        if chunked {
            write_all(&mut socket, b"\r\n").await?;
        }
    }
    if chunked {
        write_all(&mut socket, b"0\r\n\r\n").await?;
    }
    Ok(())
}

async fn read_request(
    socket: &mut TcpStream,
    token: &str,
    host: &str,
) -> Result<LocalRequest, RequestError> {
    let mut bytes = Vec::with_capacity(4096);
    let mut buffer = [0u8; 4096];
    let header_end = loop {
        if let Some(index) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break index + 4;
        }
        if bytes.len() >= MAX_REQUEST_HEADER_BYTES {
            return Err(RequestError::new(431, "Request Header Fields Too Large"));
        }
        let read = socket
            .read(&mut buffer)
            .await
            .map_err(|_| RequestError::new(400, "Bad Request"))?;
        if read == 0 {
            return Err(RequestError::new(400, "Bad Request"));
        }
        bytes.extend_from_slice(&buffer[..read]);
    };
    if header_end > MAX_REQUEST_HEADER_BYTES {
        return Err(RequestError::new(431, "Request Header Fields Too Large"));
    }
    let text = std::str::from_utf8(&bytes[..header_end])
        .map_err(|_| RequestError::new(400, "Bad Request"))?;
    parse_request(text, token, host)
}

fn parse_request(text: &str, token: &str, host: &str) -> Result<LocalRequest, RequestError> {
    if text.len() > MAX_REQUEST_HEADER_BYTES || text.contains('\0') {
        return Err(RequestError::new(431, "Request Header Fields Too Large"));
    }
    let mut lines = text.split("\r\n");
    let request_line = lines
        .next()
        .ok_or_else(|| RequestError::new(400, "Bad Request"))?;
    let mut parts = request_line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| RequestError::new(400, "Bad Request"))?;
    let target = parts
        .next()
        .ok_or_else(|| RequestError::new(400, "Bad Request"))?;
    let version = parts
        .next()
        .ok_or_else(|| RequestError::new(400, "Bad Request"))?;
    if parts.next().is_some() || !matches!(version, "HTTP/1.0" | "HTTP/1.1") {
        return Err(RequestError::new(400, "Bad Request"));
    }
    if !matches!(method, "GET" | "HEAD") {
        return Err(RequestError::new(405, "Method Not Allowed"));
    }
    if target != format!("/{token}/media") {
        return Err(RequestError::new(404, "Not Found"));
    }
    let mut range = None;
    let mut if_range = None;
    let mut hosts = 0usize;
    let mut request_host = None;
    let mut count = 0usize;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        count += 1;
        if count > MAX_REQUEST_HEADERS {
            return Err(RequestError::new(431, "Request Header Fields Too Large"));
        }
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| RequestError::new(400, "Bad Request"))?;
        if name.is_empty()
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
            || value
                .bytes()
                .any(|byte| byte < 0x20 && byte != b'\t' || byte == 0x7f)
        {
            return Err(RequestError::new(400, "Bad Request"));
        }
        let value = value.trim();
        if name.eq_ignore_ascii_case("host") {
            hosts += 1;
            request_host = Some(value);
        } else if name.eq_ignore_ascii_case("range") {
            if range.is_some() || value.len() > 256 || !value.starts_with("bytes=") {
                return Err(RequestError::new(400, "Bad Request"));
            }
            range = Some(value.to_string());
        } else if name.eq_ignore_ascii_case("if-range") {
            if if_range.is_some() || value.len() > 256 {
                return Err(RequestError::new(400, "Bad Request"));
            }
            if_range = Some(value.to_string());
        } else if name.eq_ignore_ascii_case("transfer-encoding")
            || name.eq_ignore_ascii_case("content-length") && value != "0"
        {
            return Err(RequestError::new(400, "Bad Request"));
        }
    }
    if hosts > 1
        || version == "HTTP/1.1" && hosts == 0
        || request_host.is_some_and(|request_host| !request_host.eq_ignore_ascii_case(host))
    {
        return Err(RequestError::new(400, "Bad Request"));
    }
    Ok(LocalRequest {
        head: method == "HEAD",
        range,
        if_range,
    })
}

fn response_head(
    status: StatusCode,
    headers: &HeaderMap,
    length: Option<u64>,
    chunked: bool,
) -> String {
    let reason = status.canonical_reason().unwrap_or("Unknown");
    let mut head = format!("HTTP/1.1 {} {reason}\r\n", status.as_u16());
    for name in [
        &CONTENT_TYPE,
        &CONTENT_RANGE,
        &CACHE_CONTROL,
        &DATE,
        &ETAG,
        &EXPIRES,
        &LAST_MODIFIED,
        &reqwest::header::ACCEPT_RANGES,
    ] {
        for value in headers.get_all(name) {
            if let Ok(value) = value.to_str() {
                head.push_str(name.as_str());
                head.push_str(": ");
                head.push_str(value);
                head.push_str("\r\n");
            }
        }
    }
    if let Some(length) = length {
        head.push_str("Content-Length: ");
        head.push_str(&length.to_string());
        head.push_str("\r\n");
    } else if chunked {
        head.push_str("Transfer-Encoding: chunked\r\n");
    }
    head.push_str("Connection: close\r\n\r\n");
    head
}

async fn write_error(
    socket: &mut TcpStream,
    status: u16,
    message: &str,
    head_only: bool,
) -> Result<(), RequestError> {
    let body = format!("{status} {message}\n");
    let head = format!(
        "HTTP/1.1 {status} {message}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    write_all(socket, head.as_bytes()).await?;
    if !head_only {
        write_all(socket, body.as_bytes()).await?;
    }
    Ok(())
}

async fn write_all(socket: &mut TcpStream, bytes: &[u8]) -> Result<(), RequestError> {
    timeout(CLIENT_WRITE_TIMEOUT, socket.write_all(bytes))
        .await
        .map_err(|_| RequestError::new(408, "Request Timeout"))?
        .map_err(|_| RequestError::new(400, "Bad Request"))
}

fn header_map(headers: &HttpHeaders) -> Result<HeaderMap, String> {
    if headers.0.len() > MAX_CONNECTIONS * 4 {
        return Err("ERR_PLAY_HEADERS: too many custom headers".into());
    }
    let mut result = HeaderMap::new();
    let mut total = 0usize;
    for header in &headers.0 {
        if protocol::is_forbidden_header(&header.name.to_ascii_lowercase()) {
            return Err("ERR_PLAY_HEADERS: a transport-controlled header is not allowed".into());
        }
        let name = HeaderName::from_bytes(header.name.as_bytes())
            .map_err(|_| "ERR_PLAY_HEADERS: invalid HTTP header name".to_string())?;
        let value = HeaderValue::from_str(&header.value)
            .map_err(|_| format!("ERR_PLAY_HEADERS: invalid value for header {}", header.name))?;
        total = total
            .saturating_add(header.name.len())
            .saturating_add(header.value.len());
        if header.value.len() > 8 * 1024 || total > 32 * 1024 {
            return Err("ERR_PLAY_HEADERS: custom headers exceed the transport limit".into());
        }
        result.append(name, value);
    }
    Ok(result)
}

fn random_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes)
        .map_err(|error| format!("ERR_PLAY_HEADERS: cannot create proxy token: {error}"))?;
    let mut token = String::with_capacity(bytes.len() * 2);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for byte in bytes {
        token.push(HEX[(byte >> 4) as usize] as char);
        token.push(HEX[(byte & 0x0f) as usize] as char);
    }
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::super::protocol::HttpHeader;
    use super::*;
    use std::io::{Read, Write};

    fn has_header_line(head: &str, name: &str, value: &str) -> bool {
        head.lines().any(|line| {
            line.split_once(": ")
                .is_some_and(|(actual_name, actual_value)| {
                    actual_name.eq_ignore_ascii_case(name) && actual_value == value
                })
        })
    }

    fn start_server(
        status: &'static str,
        extra_headers: impl Into<String>,
        body: &'static [u8],
        expected_requests: usize,
    ) -> (String, JoinHandle<()>, mpsc::Receiver<String>) {
        let extra_headers = extra_headers.into();
        let listener = StdTcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let (tx, rx) = mpsc::channel();
        let join = thread::spawn(move || {
            for _ in 0..expected_requests {
                loop {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            stream
                                .set_read_timeout(Some(Duration::from_secs(5)))
                                .unwrap();
                            let mut request = Vec::new();
                            let mut buffer = [0u8; 4096];
                            loop {
                                let read = stream.read(&mut buffer).unwrap();
                                if read == 0 {
                                    break;
                                }
                                request.extend_from_slice(&buffer[..read]);
                                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                                    break;
                                }
                            }
                            tx.send(String::from_utf8_lossy(&request).into_owned())
                                .unwrap();
                            let response = format!(
                                "HTTP/1.1 {status}\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            stream.write_all(response.as_bytes()).unwrap();
                            stream.write_all(body).unwrap();
                            stream.flush().unwrap();
                            break;
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => panic!("test upstream accept failed: {error}"),
                    }
                }
            }
        });
        (format!("http://{address}"), join, rx)
    }

    #[test]
    fn rejects_non_http_sources_and_credential_urls() {
        let headers = HttpHeaders(vec![HttpHeader {
            name: "Referer".into(),
            value: "https://example.test".into(),
        }]);
        assert!(HeaderProxy::start(Url::parse("file:///D:/movie.mp4").unwrap(), &headers).is_err());
        assert!(HeaderProxy::start(Url::parse("film:///D:/movie.mp4").unwrap(), &headers).is_err());
        assert!(HeaderProxy::start(
            Url::parse("https://user:pass@example.test/movie.mp4").unwrap(),
            &headers
        )
        .is_err());
        assert!(header_map(&HttpHeaders(vec![HttpHeader {
            name: "Host".into(),
            value: "other.test".into(),
        }]))
        .is_err());
    }

    #[test]
    fn local_request_parser_rejects_absolute_targets_bodies_and_oversized_headers() {
        let token = "a".repeat(64);
        let host = "127.0.0.1:1234";
        let valid = parse_request(
            &format!("GET /{token}/media HTTP/1.1\r\nHost: {host}\r\nRange: bytes=0-99\r\n\r\n"),
            &token,
            host,
        )
        .unwrap();
        assert_eq!(valid.range.as_deref(), Some("bytes=0-99"));
        assert!(parse_request(
            &format!("GET http://example.test/{token}/media HTTP/1.1\r\nHost: {host}\r\n\r\n"),
            &token,
            host
        )
        .is_err());
        assert!(parse_request(
            &format!("POST /{token}/media HTTP/1.1\r\nHost: {host}\r\nContent-Length: 1\r\n\r\n"),
            &token,
            host
        )
        .is_err());
        assert!(parse_request(
            &format!(
                "GET /{token}/media HTTP/1.1\r\nHost: {host}\r\nX: {}\r\n\r\n",
                "a".repeat(MAX_REQUEST_HEADER_BYTES)
            ),
            &token,
            host
        )
        .is_err());
        assert!(parse_request(
            &format!("GET /{token}/media HTTP/1.1\r\nHost: other.test\r\n\r\n"),
            &token,
            host
        )
        .is_err());
        assert!(parse_request(
            &format!("GET /{token}/media HTTP/1.1\r\nHost: {host}\r\nHost: {host}\r\n\r\n"),
            &token,
            host
        )
        .is_err());
        assert!(parse_request(
            &format!("GET /wrong/media HTTP/1.1\r\nHost: {host}\r\n\r\n"),
            &token,
            host
        )
        .is_err());
    }

    #[tokio::test]
    async fn forwards_headers_and_ranges_and_closes_on_drop() {
        let (upstream, server, requests) = start_server(
            "206 Partial Content",
            "Content-Type: video/mp4\r\nContent-Range: bytes 2-5/10\r\nAccept-Ranges: bytes\r\nX-Upstream-Secret: hidden\r\n",
            b"2345",
            1,
        );
        let headers = HttpHeaders(vec![
            HttpHeader {
                name: "Authorization".into(),
                value: "Bearer test-token".into(),
            },
            HttpHeader {
                name: "Referer".into(),
                value: "https://example.test/".into(),
            },
        ]);
        let proxy = HeaderProxy::start(
            Url::parse(&format!("{upstream}/movie.mp4?x=1")).unwrap(),
            &headers,
        )
        .unwrap();
        let proxy_address = Url::parse(proxy.url())
            .unwrap()
            .socket_addrs(|| Some(80))
            .unwrap()[0];
        let client = Client::builder().no_proxy().build().unwrap();
        let response = client
            .get(proxy.url())
            .header(RANGE, "bytes=2-5")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.headers()[CONTENT_RANGE], "bytes 2-5/10");
        assert!(response.headers().get("x-upstream-secret").is_none());
        assert_eq!(response.bytes().await.unwrap().as_ref(), b"2345");
        let request = requests.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            has_header_line(&request, "Authorization", "Bearer test-token"),
            "{request:?}"
        );
        assert!(
            has_header_line(&request, "Referer", "https://example.test/"),
            "{request:?}"
        );
        assert!(
            has_header_line(&request, "Range", "bytes=2-5"),
            "{request:?}"
        );
        assert!(request.contains("GET /movie.mp4?x=1 HTTP/1.1\r\n"));
        server.join().unwrap();

        let rejected = client
            .get(format!("http://{proxy_address}/wrong"))
            .send()
            .await
            .unwrap();
        assert_eq!(rejected.status(), StatusCode::NOT_FOUND);
        drop(proxy);
        assert!(StdTcpStream::connect(proxy_address).is_err());
    }

    #[tokio::test]
    async fn accepts_large_stream_without_buffering_the_whole_file() {
        let listener = StdTcpListener::bind("127.0.0.1:0").unwrap();
        let upstream = listener.local_addr().unwrap();
        let length = 64_u64 * 1024 * 1024 * 1024;
        let (release_tx, release_rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0u8; 1024];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let count = socket.read(&mut buffer).unwrap();
                assert!(count > 0);
                request.extend_from_slice(&buffer[..count]);
            }
            assert!(has_header_line(
                &String::from_utf8_lossy(&request),
                "Range",
                "bytes=0-"
            ));
            write!(socket, "HTTP/1.1 206 Partial Content\r\nContent-Type: video/x-matroska\r\nContent-Length: {length}\r\nContent-Range: bytes 0-{}/{length}\r\nConnection: close\r\n\r\ntest", length - 1).unwrap();
            let _ = release_rx.recv_timeout(Duration::from_secs(10));
        });
        let proxy = HeaderProxy::start(
            Url::parse(&format!("http://{upstream}/stream/movie.mkv?play")).unwrap(),
            &HttpHeaders(vec![HttpHeader {
                name: "Referer".into(),
                value: "https://example.test/".into(),
            }]),
        )
        .unwrap();
        let mut response = Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(proxy.url())
            .header(RANGE, "bytes=0-")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.content_length(), Some(length));
        assert_eq!(response.chunk().await.unwrap().unwrap().as_ref(), b"test");
        drop(response);
        let _ = release_tx.send(());
        drop(proxy);
        server.join().unwrap();
    }

    #[tokio::test]
    async fn unreachable_redirect_fails_without_exposing_location() {
        let (first, first_server, first_requests) = start_server(
            "302 Found",
            "Location: http://127.0.0.1:1/stolen\r\n",
            b"",
            1,
        );
        let proxy = HeaderProxy::start(
            Url::parse(&format!("{first}/movie.mp4")).unwrap(),
            &HttpHeaders(vec![HttpHeader {
                name: "Referer".into(),
                value: "https://example.test".into(),
            }]),
        )
        .unwrap();
        let client = Client::builder().no_proxy().build().unwrap();
        let response = client.get(proxy.url()).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        assert!(response.headers().get(reqwest::header::LOCATION).is_none());
        assert!(!response.text().await.unwrap().contains("stolen"));
        first_requests.recv_timeout(Duration::from_secs(5)).unwrap();
        first_server.join().unwrap();
    }

    #[tokio::test]
    async fn pidtor_redirect_uses_destination_basic_auth_and_preserves_range_without_leaking_headers(
    ) {
        let (third, third_server, third_requests) = start_server(
            "206 Partial Content",
            "Content-Range: bytes 2-5/10\r\n",
            b"2345",
            1,
        );
        let (second, second_server, second_requests) =
            start_server("302 Found", format!("Location: {third}/media\r\n"), b"", 1);
        let authenticated = second.replacen("http://", "http://test:p%40ss@", 1);
        let (first, first_server, first_requests) = start_server(
            "302 Found",
            format!("Location: {authenticated}/stream?play\r\n"),
            b"",
            1,
        );
        let headers = HttpHeaders(vec![
            HttpHeader {
                name: "Authorization".into(),
                value: "Bearer original".into(),
            },
            HttpHeader {
                name: "Cookie".into(),
                value: "session=private".into(),
            },
            HttpHeader {
                name: "X-Api-Key".into(),
                value: "private".into(),
            },
        ]);
        let proxy = HeaderProxy::start(
            Url::parse(&format!("{first}/lite/pidtor/stream")).unwrap(),
            &headers,
        )
        .unwrap();
        let response = Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(proxy.url())
            .header(RANGE, "bytes=2-5")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.bytes().await.unwrap().as_ref(), b"2345");
        let a = first_requests.recv_timeout(Duration::from_secs(5)).unwrap();
        let b = second_requests
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        let c = third_requests.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(has_header_line(&a, "Authorization", "Bearer original"));
        assert!(has_header_line(&b, "Authorization", "Basic dGVzdDpwQHNz"));
        assert!(!b.to_ascii_lowercase().contains("cookie:"));
        assert!(!b.to_ascii_lowercase().contains("x-api-key:"));
        assert!(!c.to_ascii_lowercase().contains("authorization:"));
        for req in [&a, &b, &c] {
            assert!(has_header_line(req, "Range", "bytes=2-5"));
        }
        first_server.join().unwrap();
        second_server.join().unwrap();
        third_server.join().unwrap();
    }

    #[test]
    fn response_header_allowlist_drops_hop_by_hop_and_location() {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("video/mp4"));
        headers.insert(CONTENT_LENGTH, HeaderValue::from_static("10"));
        headers.insert("connection", HeaderValue::from_static("keep-alive"));
        headers.insert(
            reqwest::header::LOCATION,
            HeaderValue::from_static("https://other.test/"),
        );
        let head = response_head(StatusCode::OK, &headers, Some(10), false);
        assert!(
            has_header_line(&head, "Content-Type", "video/mp4"),
            "{head:?}"
        );
        assert!(has_header_line(&head, "Content-Length", "10"), "{head:?}");
        assert!(!head.to_ascii_lowercase().contains("keep-alive"));
        assert!(!head.to_ascii_lowercase().contains("location:"));
    }

    #[test]
    fn proxy_thread_does_not_leave_a_listener_after_shutdown() {
        let (upstream, server, _) = start_server("200 OK", "Content-Type: video/mp4\r\n", b"x", 0);
        let proxy = HeaderProxy::start(
            Url::parse(&format!("{upstream}/movie.mp4")).unwrap(),
            &HttpHeaders(vec![HttpHeader {
                name: "Referer".into(),
                value: "https://example.test".into(),
            }]),
        )
        .unwrap();
        let address = Url::parse(proxy.url())
            .unwrap()
            .socket_addrs(|| Some(80))
            .unwrap()[0];
        assert!(StdTcpStream::connect(address).is_ok());
        drop(proxy);
        assert!(StdTcpStream::connect(address).is_err());
        server.join().unwrap();
    }
}
