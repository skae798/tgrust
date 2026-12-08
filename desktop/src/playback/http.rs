use super::*;
use bytes::Bytes;
use futures_util::TryStreamExt;
use http_body_util::{BodyExt, Full, StreamBody, combinators::UnsyncBoxBody};
use hyper::{
    Request, Response, StatusCode,
    body::{Frame, Incoming},
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
type Body = UnsyncBoxBody<Bytes, std::io::Error>;
impl Playback {
    pub fn serve(&self, runtime: &Handle) -> Result<super::Server> {
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        self.0.port.store(port, Ordering::Release);
        let store = self.clone();
        let task = runtime.spawn(async move {
            let Ok(listener) = tokio::net::TcpListener::from_std(listener) else {
                return;
            };
            let slots = Arc::new(Semaphore::new(4));
            let mut connections = tokio::task::JoinSet::new();
            loop {
                while connections.try_join_next().is_some() {}
                tokio::select! {
                    result = listener.accept() => {
                        let Ok((socket, peer)) = result else { tokio::time::sleep(Duration::from_millis(100)).await; continue };
                        if !peer.ip().is_loopback() { continue; }
                        let Ok(permit) = slots.clone().try_acquire_owned() else { continue };
                        connections.spawn(serve_socket(store.clone(), socket, permit, port));
                    },
                    _ = connections.join_next(), if !connections.is_empty() => {},
                }
            }
        });
        Ok(Server {
            task,
            store: Arc::downgrade(&self.0),
        })
    }
    async fn respond(&self, request: Request<Incoming>, port: u16) -> Response<Body> {
        let origin = request
            .headers()
            .get("origin")
            .and_then(|s| s.to_str().ok());
        let allowed_origin = origin.filter(|o| {
            matches!(
                *o,
                "tauri://localhost" | "http://tauri.localhost" | "http://localhost:1420"
            )
        });
        if request.headers().get("host").and_then(|s| s.to_str().ok())
            != Some(format!("127.0.0.1:{port}").as_str())
            || request.uri().authority().is_some()
            || request.uri().query().is_some()
            || (request.headers().contains_key("origin") && allowed_origin.is_none())
        {
            return response(403, None, None, None, None);
        }
        let method = request.method().as_str();
        if !matches!(method, "GET" | "HEAD" | "OPTIONS") {
            return response(405, None, None, None, allowed_origin);
        }
        let Some(token) = request
            .uri()
            .path()
            .strip_prefix("/play/")
            .filter(|s| s.len() == 48 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        else {
            return response(404, None, None, None, allowed_origin);
        };
        let entry = self
            .0
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entries
            .get(token)
            .cloned();
        let Some(entry) = entry.filter(|e| !*e.stop.borrow() && !*e.connection_stop.borrow())
        else {
            return response(410, None, None, None, allowed_origin);
        };
        if method == "OPTIONS" {
            return response(204, None, None, None, allowed_origin);
        }
        let range = request
            .headers()
            .get("range")
            .map(|s| s.to_str().unwrap_or("invalid"));
        let Ok((start, end)) = parse_range(range, entry.size) else {
            return response(
                416,
                None,
                Some(format!("bytes */{}", entry.size)),
                None,
                allowed_origin,
            );
        };
        let content_range = range.map(|_| format!("bytes {start}-{end}/{}", entry.size));
        let mut result = response(
            if range.is_some() { 206 } else { 200 },
            Some(entry.mime),
            content_range,
            Some(end - start + 1),
            allowed_origin,
        );
        result.extensions_mut().insert(Lease {
            stop: entry.stop.subscribe(),
            connection: entry.connection_stop.clone(),
        });
        if method != "HEAD" {
            let stream = futures_util::stream::try_unfold(
                (entry, start),
                move |(entry, cursor)| async move {
                    if cursor > end {
                        return Ok::<_, std::io::Error>(None);
                    }
                    let count = (end - cursor + 1).min(CHUNK as u64) as usize;
                    let bytes = entry
                        .read(cursor, count)
                        .await
                        .map_err(std::io::Error::other)?;
                    Ok(Some((Bytes::from(bytes), (entry, cursor + count as u64))))
                },
            )
            .map_ok(Frame::data);
            *result.body_mut() = StreamBody::new(stream).boxed_unsync();
        }
        result
    }
}
#[derive(Clone)]
struct Lease {
    stop: watch::Receiver<bool>,
    connection: watch::Receiver<bool>,
}
async fn serve_socket(
    store: Playback,
    socket: tokio::net::TcpStream,
    _permit: OwnedSemaphorePermit,
    port: u16,
) {
    let (active, mut receiver) = watch::channel(None::<Lease>);
    let service = service_fn(move |request| {
        let store = store.clone();
        let active = active.clone();
        async move {
            let response = store.respond(request, port).await;
            if let Some(lease) = response.extensions().get::<Lease>() {
                active.send_replace(Some(lease.clone()));
            }
            Ok::<_, std::convert::Infallible>(response)
        }
    });
    let mut builder = hyper::server::conn::http1::Builder::new();
    builder
        .keep_alive(false)
        .max_buf_size(8192)
        .timer(TokioTimer::new())
        .header_read_timeout(Duration::from_secs(5));
    let connection = builder.serve_connection(TokioIo::new(socket), service);
    let revoked = async {
        let mut lease = loop {
            let lease = receiver.borrow_and_update().clone();
            if let Some(lease) = lease {
                break lease;
            }
            if receiver.changed().await.is_err() {
                return;
            }
        };
        if *lease.stop.borrow() || *lease.connection.borrow() {
            return;
        }
        tokio::select! { _ = lease.stop.changed() => {}, _ = lease.connection.changed() => {} }
    };
    // Revocation must also interrupt socket backpressure, where the body is not
    // being polled. Otherwise a paused webview could retain the session-file lock.
    tokio::select! { _ = connection => {}, _ = revoked => {} }
}
pub struct Server {
    store: std::sync::Weak<Inner>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
        if let Some(store) = self.store.upgrade() {
            store.port.store(0, Ordering::Release);
            let mut state = store.state.lock().unwrap_or_else(|e| e.into_inner());
            for entry in state.entries.values() {
                entry.revoke();
            }
            for pending in state.pending.values() {
                pending.stop.send_replace(true);
            }
            state.entries.clear();
            state.pending.clear();
            state.cancelled.clear();
        }
    }
}
fn response(
    status: u16,
    mime: Option<&str>,
    range: Option<String>,
    length: Option<u64>,
    origin: Option<&str>,
) -> Response<Body> {
    let mut builder = Response::builder()
        .status(StatusCode::from_u16(status).unwrap())
        .header("cache-control", "no-store")
        .header("x-content-type-options", "nosniff")
        .header("content-security-policy", "default-src 'none'")
        .header("accept-ranges", "bytes")
        .header("access-control-allow-methods", "GET, HEAD, OPTIONS")
        .header("access-control-allow-headers", "Range")
        .header(
            "access-control-expose-headers",
            "Content-Range, Content-Length, Accept-Ranges",
        );
    if let Some(mime) = mime {
        builder = builder.header("content-type", mime);
    }
    if let Some(range) = range {
        builder = builder.header("content-range", range);
    }
    if let Some(length) = length {
        builder = builder.header("content-length", length);
    }
    if let Some(origin) = origin {
        builder = builder
            .header("access-control-allow-origin", origin)
            .header("vary", "Origin");
    }
    builder
        .body(
            Full::<Bytes>::new(Bytes::new())
                .map_err(|never| match never {})
                .boxed_unsync(),
        )
        .unwrap()
}
fn parse_range(range: Option<&str>, size: u64) -> Result<(u64, u64)> {
    ensure!(size > 0, "Нет медиа");
    let Some(range) = range else {
        return Ok((0, size - 1));
    };
    let (start, end) = range
        .strip_prefix("bytes=")
        .and_then(|s| s.split_once('-'))
        .context("Неверный диапазон")?;
    ensure!(
        start.bytes().all(|b| b.is_ascii_digit()) && end.bytes().all(|b| b.is_ascii_digit()),
        "Неверный диапазон"
    );
    if start.is_empty() {
        let count: u64 = end.parse()?;
        ensure!(count > 0, "Пустой диапазон");
        return Ok((size.saturating_sub(count), size - 1));
    }
    let start: u64 = start.parse()?;
    let end = if end.is_empty() {
        size - 1
    } else {
        end.parse::<u64>()?.min(size - 1)
    };
    ensure!(start <= end && start < size, "Диапазон вне медиа");
    Ok((start, end))
}
