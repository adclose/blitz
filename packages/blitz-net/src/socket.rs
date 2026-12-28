//! The [WebSocket protocol](https://www.rfc-editor.org/rfc/rfc6455)

use blitz_traits::net::http::header::{HeaderName, HeaderValue};
use blitz_traits::net::http::{HeaderMap, header};
use blitz_traits::net::{SocketCommand, SocketEvent, SocketRequest, Url};
use futures_util::{SinkExt as _, StreamExt as _};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::Duration;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::{
    Error, Message,
    error::CapacityError,
    handshake::{client::generate_key, derive_accept_key},
    protocol::{CloseFrame, Role, frame::coding::CloseCode},
};

use crate::script::{ScriptClients, blocked, check_url};
use crate::{ProviderError, USER_AGENT, send};

/// How long the server has to answer when a connection is closed
const CLOSE_TIMEOUT: Duration = Duration::from_secs(10);
/// The code of a connection that ended without being closed
const ABNORMAL_CLOSURE: u16 = 1006;
/// The code of a connection that was closed without a code
const NO_STATUS: u16 = 1005;

type Stream = WebSocketStream<reqwest::Upgraded>;

/// Open a connection, and pass messages on until it is closed. It is also closed when `commands`
/// has no sender any more.
pub(crate) async fn run(
    clients: ScriptClients,
    request: SocketRequest,
    mut commands: UnboundedReceiver<SocketCommand>,
    report: impl Fn(SocketEvent),
) {
    let connected = {
        let connect = Box::pin(connect(clients, &request));
        // Whoever closes it before it is open doesn't want to wait.
        let canceled = async {
            while let Some(command) = commands.recv().await {
                if matches!(command, SocketCommand::Close(_)) {
                    break;
                }
            }
        };
        tokio::select! {
            connected = connect => connected,
            () = canceled => blocked("it was closed before it was open"),
        }
    };
    let (mut stream, protocol) = match connected {
        Ok(connected) => connected,
        Err(error) => {
            report(SocketEvent::Failed(error.to_string()));
            report(closed(ABNORMAL_CLOSURE, "", false));
            return;
        }
    };
    report(SocketEvent::Opened { protocol });
    let (code, reason, was_clean) = exchange(&mut stream, &mut commands, &report).await;
    report(closed(code, &reason, was_clean));
}

fn closed(code: u16, reason: &str, was_clean: bool) -> SocketEvent {
    SocketEvent::Closed {
        code,
        reason: reason.to_string(),
        was_clean,
    }
}

/// Returns the code and the reason of the end, and whether both sides have agreed to it.
async fn exchange(
    stream: &mut Stream,
    commands: &mut UnboundedReceiver<SocketCommand>,
    report: &impl Fn(SocketEvent),
) -> (u16, String, bool) {
    let mut received = None;
    let mut deadline = None;
    let has_ended = |received: Option<(u16, String)>, is_clean: bool| match received {
        Some((code, reason)) => (code, reason, is_clean),
        None => (ABNORMAL_CLOSURE, String::new(), false),
    };
    loop {
        let is_closing = deadline.is_some();
        let timeout = async {
            match deadline {
                Some(deadline) => tokio::time::sleep_until(deadline).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            command = commands.recv(), if !is_closing => {
                let (message, len) = match command {
                    Some(SocketCommand::Text(text)) => {
                        let len = text.len();
                        (Message::Text(text.into()), len)
                    }
                    Some(SocketCommand::Binary(bytes)) => {
                        let len = bytes.len();
                        (Message::Binary(bytes), len)
                    }
                    Some(SocketCommand::Close(frame)) => {
                        deadline = Some(tokio::time::Instant::now() + CLOSE_TIMEOUT);
                        let frame = frame.map(|(code, reason)| CloseFrame {
                            code: CloseCode::from(code),
                            reason: reason.into(),
                        });
                        (Message::Close(frame), 0)
                    }
                    // The document is gone.
                    None => {
                        deadline = Some(tokio::time::Instant::now() + CLOSE_TIMEOUT);
                        let frame = CloseFrame { code: CloseCode::Away, reason: "".into() };
                        (Message::Close(Some(frame)), 0)
                    }
                };
                if stream.send(message).await.is_err() {
                    return has_ended(received, false);
                }
                if len > 0 {
                    report(SocketEvent::Sent(len));
                }
            }
            message = stream.next() => match message {
                Some(Ok(Message::Text(text))) if !is_closing => {
                    report(SocketEvent::Text(text.as_str().to_string()));
                }
                Some(Ok(Message::Binary(bytes))) if !is_closing => {
                    report(SocketEvent::Binary(bytes));
                }
                Some(Ok(Message::Close(frame))) => {
                    // The library answers, and the stream ends once that is sent.
                    received = Some(match frame {
                        Some(frame) => (frame.code.into(), frame.reason.to_string()),
                        None => (NO_STATUS, String::new()),
                    });
                    if !is_closing {
                        deadline = Some(tokio::time::Instant::now() + CLOSE_TIMEOUT);
                    }
                }
                Some(Ok(_)) => {}
                None | Some(Err(Error::ConnectionClosed)) => return has_ended(received, true),
                Some(Err(error)) => {
                    let code = match &error {
                        Error::Protocol(_) => Some(CloseCode::Protocol),
                        Error::Utf8(_) => Some(CloseCode::Invalid),
                        Error::Capacity(CapacityError::MessageTooLong { .. }) => Some(CloseCode::Size),
                        _ => None,
                    };
                    if let Some(code) = code {
                        let frame = CloseFrame { code, reason: "".into() };
                        let _ = stream.send(Message::Close(Some(frame))).await;
                    }
                    if received.is_none() {
                        report(SocketEvent::Failed(error.to_string()));
                    }
                    return has_ended(received, false);
                }
            },
            () = timeout => return has_ended(received, false),
        }
    }
}

/// Returns the connection and the protocol that the server has chosen.
async fn connect(
    clients: ScriptClients,
    request: &SocketRequest,
) -> Result<(Stream, String), ProviderError> {
    let mut http_url: Url = request.request.url.clone();
    let scheme = match http_url.scheme() {
        "ws" | "http" => "http",
        "wss" | "https" => "https",
        _ => return blocked("the URL is not a WebSocket URL"),
    };
    // The port stays the same, as the default ports are.
    if http_url.scheme() != scheme {
        let text = http_url.as_str();
        let rest = text
            .split_once(':')
            .map(|(_, rest)| rest)
            .unwrap_or_default();
        http_url = Url::parse(&format!("{scheme}:{rest}"))
            .map_err(|_| ProviderError::Blocked("the URL is invalid".to_string()))?;
    }
    check_url(&http_url, &request.origin)?;

    let key = generate_key();
    let origin = HeaderValue::from_str(&request.origin.ascii_serialization())
        .unwrap_or(HeaderValue::from_static("null"));
    let mut builder = clients
        .sockets
        .get(http_url.clone())
        .header(header::USER_AGENT, USER_AGENT)
        .header(header::ORIGIN, origin)
        .header(header::CACHE_CONTROL, "no-cache")
        .header(header::CONNECTION, "Upgrade")
        .header(header::UPGRADE, "websocket")
        .header(header::SEC_WEBSOCKET_VERSION, "13")
        .header(header::SEC_WEBSOCKET_KEY, &key);
    if !request.protocols.is_empty() {
        let protocols = request.protocols.join(", ");
        builder = builder.header(header::SEC_WEBSOCKET_PROTOCOL, protocols);
    }
    // Cookies are chosen by the URL that is really requested.
    let mut cookie_request = request.request.clone();
    cookie_request.url = http_url;
    #[allow(clippy::useless_conversion, reason = "depends on the features")]
    let builder = builder.into();
    let response = send(builder, &cookie_request, Some(&request.origin)).await?;
    if response.status() != 101 {
        return blocked(&format!("the server answered with {}", response.status()));
    }
    let headers = response.headers();
    let is_accepted = has_token(headers, &header::UPGRADE, "websocket")
        && has_token(headers, &header::CONNECTION, "upgrade")
        && headers
            .get(header::SEC_WEBSOCKET_ACCEPT)
            .is_some_and(|accept| {
                accept.as_bytes() == derive_accept_key(key.as_bytes()).as_bytes()
            });
    if !is_accepted {
        return blocked("the server doesn't answer like a WebSocket server");
    }
    if headers.contains_key(header::SEC_WEBSOCKET_EXTENSIONS) {
        return blocked("the server uses an extension that wasn't offered");
    }
    let protocol = match headers.get(header::SEC_WEBSOCKET_PROTOCOL) {
        Some(protocol) => protocol.to_str().unwrap_or_default().to_string(),
        None => String::new(),
    };
    let is_expected = match protocol.as_str() {
        "" => request.protocols.is_empty(),
        protocol => request.protocols.iter().any(|offered| offered == protocol),
    };
    if !is_expected {
        return blocked("the server uses another protocol");
    }
    let upgraded = response.upgrade().await?;
    let stream = WebSocketStream::from_raw_socket(upgraded, Role::Client, None).await;
    Ok((stream, protocol))
}

fn has_token(headers: &HeaderMap, name: &HeaderName, token: &str) -> bool {
    let values = headers.get_all(name).iter();
    let values = values.filter_map(|value| value.to_str().ok());
    values
        .flat_map(|value| value.split(','))
        .any(|value| value.trim().eq_ignore_ascii_case(token))
}
