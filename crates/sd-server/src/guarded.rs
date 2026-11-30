//! The TCP listener of the venue-facing commentary port: caps open connections, the size of the
//! request head (request line + headers) and the time a client may take to send it.

use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::serve::Listener;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::Sleep;

/// Largest request head (request line + headers), in bytes. Bigger heads end the connection.
pub const MAX_HEAD: usize = 8 * 1024;
/// Time from accept to the end of the request head. Slower or silent clients are cut off.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Open TCP connections at once (feed clients included). Over this, new ones are closed at once.
pub const MAX_CONNECTIONS: usize = 32;

const END: &[u8; 4] = b"\r\n\r\n";

pub struct Guarded {
    inner: TcpListener,
    open: Arc<AtomicUsize>,
}

impl Guarded {
    pub fn new(inner: TcpListener) -> Self {
        Guarded {
            inner,
            open: Arc::new(AtomicUsize::new(0)),
        }
    }
}

impl Listener for Guarded {
    type Io = GuardedIo;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (GuardedIo, SocketAddr) {
        loop {
            match self.inner.accept().await {
                Ok((tcp, addr)) => {
                    if self.open.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                        self.open.fetch_sub(1, Ordering::SeqCst);
                        drop(tcp);
                        continue;
                    }
                    let _ = tcp.set_nodelay(true);
                    let io = GuardedIo {
                        tcp,
                        head: Some(Head {
                            seen: 0,
                            matched: 0,
                            deadline: Box::pin(tokio::time::sleep(HANDSHAKE_TIMEOUT)),
                        }),
                        open: self.open.clone(),
                    };
                    return (io, addr);
                }
                // Out of sockets or a reset during accept: back off briefly, keep serving.
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }
}

/// Progress through the first request head.
struct Head {
    seen: usize,
    /// How many bytes of `\r\n\r\n` the stream currently ends with.
    matched: usize,
    deadline: Pin<Box<Sleep>>,
}

impl Head {
    /// Feed newly read bytes. `Ok(true)` once the head is complete.
    fn scan(&mut self, bytes: &[u8]) -> io::Result<bool> {
        for &b in bytes {
            self.seen += 1;
            if b == END[self.matched] {
                self.matched += 1;
            } else {
                self.matched = usize::from(b == b'\r');
            }
            if self.matched == END.len() {
                return Ok(true);
            }
            if self.seen >= MAX_HEAD {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "request head too large"));
            }
        }
        Ok(false)
    }
}

/// One accepted connection. Only the first request head is checked: every plain HTTP response
/// on this port closes the connection, and after a WebSocket upgrade the frame limits apply.
pub struct GuardedIo {
    tcp: TcpStream,
    head: Option<Head>,
    open: Arc<AtomicUsize>,
}

impl Drop for GuardedIo {
    fn drop(&mut self) {
        self.open.fetch_sub(1, Ordering::SeqCst);
    }
}

impl AsyncRead for GuardedIo {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let Some(head) = this.head.as_mut() else {
            return Pin::new(&mut this.tcp).poll_read(cx, buf);
        };
        let before = buf.filled().len();
        match Pin::new(&mut this.tcp).poll_read(cx, buf) {
            Poll::Ready(Ok(())) => {
                if head.scan(&buf.filled()[before..])? {
                    this.head = None;
                }
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
            Poll::Pending => match head.deadline.as_mut().poll(cx) {
                Poll::Ready(()) => Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "request head too slow",
                ))),
                Poll::Pending => Poll::Pending,
            },
        }
    }
}

impl AsyncWrite for GuardedIo {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().tcp).poll_write(cx, buf)
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().tcp).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.tcp.is_write_vectored()
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().tcp).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().tcp).poll_shutdown(cx)
    }
}
