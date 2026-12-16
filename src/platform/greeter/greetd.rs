use serde_json::{Value, json};
use std::fmt::{self, Debug, Formatter};
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;

use crate::platform::security::pam;

pub const SOCKET_VARIABLE: &str = "GREETD_SOCK";
const RESPONSE_LIMIT_BYTES: usize = 64 * 1024;
const HEADER_BYTES: usize = 4;
const MAX_ESCAPED_CHAR_BYTES: usize = 6;

#[derive(PartialEq)]
pub struct Secret(String);

impl Secret {
    pub fn new(text: String) -> Self {
        Secret(text)
    }
}

impl Debug for Secret {
    fn fmt(&self, formatter: &mut Formatter) -> fmt::Result {
        formatter.write_str("Secret")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        pam::wipe(&mut std::mem::take(&mut self.0).into_bytes());
    }
}

#[derive(Debug, PartialEq)]
pub enum Request {
    CreateSession {
        username: String,
    },
    PostAuthMessageResponse {
        response: Option<Secret>,
    },
    StartSession {
        command: Vec<String>,
        environment: Vec<String>,
    },
    CancelSession,
}

impl Request {
    fn encode_payload(&self) -> Vec<u8> {
        let value = match self {
            Request::PostAuthMessageResponse {
                response: Some(response),
            } => return encode_secret_response(response),
            Request::PostAuthMessageResponse { response: None } => {
                json!({"type": "post_auth_message_response"})
            }
            Request::CreateSession { username } => {
                json!({"type": "create_session", "username": username})
            }
            Request::StartSession {
                command,
                environment,
            } => json!({"type": "start_session", "cmd": command, "env": environment}),
            Request::CancelSession => json!({"type": "cancel_session"}),
        };
        value.to_string().into_bytes()
    }
}

// A buffer that grows leaves its old allocation behind unwiped, so this one starts large enough.
fn encode_secret_response(response: &Secret) -> Vec<u8> {
    const PREFIX: &[u8] = br#"{"type":"post_auth_message_response","response":"#;
    let capacity = PREFIX.len() + response.0.len() * MAX_ESCAPED_CHAR_BYTES + "\"\"}".len();
    let mut payload = Vec::with_capacity(capacity);
    payload.extend_from_slice(PREFIX);
    serde_json::to_writer(&mut payload, &response.0).expect("a string serializes into memory");
    payload.push(b'}');
    payload
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MessageKind {
    Visible,
    Secret,
    Info,
    Error,
}

#[derive(Debug, PartialEq)]
pub enum Response {
    Success,
    AuthError,
    Error { description: String },
    AuthMessage { kind: MessageKind, text: String },
}

impl Response {
    fn parse(payload: &[u8]) -> Option<Self> {
        let value: Value = serde_json::from_slice(payload).ok()?;
        let text = |key: &str| value.get(key).and_then(Value::as_str);
        match text("type")? {
            "success" => Some(Response::Success),
            "error" if text("error_type")? == "auth_error" => Some(Response::AuthError),
            "error" => Some(Response::Error {
                description: text("description").unwrap_or_default().to_owned(),
            }),
            "auth_message" => Some(Response::AuthMessage {
                kind: match text("auth_message_type")? {
                    "visible" => MessageKind::Visible,
                    "secret" => MessageKind::Secret,
                    "info" => MessageKind::Info,
                    "error" => MessageKind::Error,
                    _ => return None,
                },
                text: text("auth_message")?.trim().to_owned(),
            }),
            _ => None,
        }
    }
}

pub struct Connection {
    stream: UnixStream,
}

impl Connection {
    pub fn open() -> io::Result<Self> {
        let path = std::env::var_os(SOCKET_VARIABLE).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("{SOCKET_VARIABLE} is not set, so greetd did not start this greeter"),
            )
        })?;
        Ok(Connection {
            stream: UnixStream::connect(path)?,
        })
    }

    pub fn exchange(&mut self, request: &Request) -> io::Result<Response> {
        let mut payload = request.encode_payload();
        let result = self.send(&payload);
        pam::wipe(&mut payload);
        result?;
        self.receive()
    }

    fn send(&mut self, payload: &[u8]) -> io::Result<()> {
        let length = u32::try_from(payload.len()).map_err(io::Error::other)?;
        self.stream.write_all(&length.to_ne_bytes())?;
        self.stream.write_all(payload)
    }

    fn receive(&mut self) -> io::Result<Response> {
        let mut header = [0; HEADER_BYTES];
        self.stream.read_exact(&mut header)?;
        let length = u32::from_ne_bytes(header) as usize;
        if length > RESPONSE_LIMIT_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("greetd announced a response of {length} bytes"),
            ));
        }
        let mut payload = vec![0; length];
        self.stream.read_exact(&mut payload)?;
        Response::parse(&payload).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "greetd sent a response this greeter does not know",
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_response(stream: &mut UnixStream, payload: &str) {
        stream
            .write_all(&(payload.len() as u32).to_ne_bytes())
            .unwrap();
        stream.write_all(payload.as_bytes()).unwrap();
    }

    fn read_request(stream: &mut UnixStream) -> Value {
        let mut header = [0; HEADER_BYTES];
        stream.read_exact(&mut header).unwrap();
        let mut payload = vec![0; u32::from_ne_bytes(header) as usize];
        stream.read_exact(&mut payload).unwrap();
        serde_json::from_slice(&payload).unwrap()
    }

    fn exchange_with_fake(request: Request, response: &str) -> (Value, io::Result<Response>) {
        let (stream, mut fake_greetd) = UnixStream::pair().unwrap();
        let response = response.to_owned();
        let thread = std::thread::spawn(move || {
            let request = read_request(&mut fake_greetd);
            write_response(&mut fake_greetd, &response);
            request
        });
        let result = Connection { stream }.exchange(&request);
        (thread.join().unwrap(), result)
    }

    #[test]
    fn every_request_reaches_greetd_in_its_protocol() {
        let cases = [
            (
                Request::CreateSession {
                    username: "mia".to_owned(),
                },
                json!({"type": "create_session", "username": "mia"}),
            ),
            (
                Request::PostAuthMessageResponse {
                    response: Some(Secret::new("pä\"ss\\\u{1}word".to_owned())),
                },
                json!({"type": "post_auth_message_response", "response": "pä\"ss\\\u{1}word"}),
            ),
            (
                Request::PostAuthMessageResponse { response: None },
                json!({"type": "post_auth_message_response"}),
            ),
            (
                Request::StartSession {
                    command: vec!["/usr/bin/start-hyprland".to_owned()],
                    environment: vec!["XDG_SESSION_TYPE=wayland".to_owned()],
                },
                json!({
                    "type": "start_session",
                    "cmd": ["/usr/bin/start-hyprland"],
                    "env": ["XDG_SESSION_TYPE=wayland"],
                }),
            ),
            (Request::CancelSession, json!({"type": "cancel_session"})),
        ];
        for (request, expected) in cases {
            let (received, result) = exchange_with_fake(request, r#"{"type":"success"}"#);
            assert_eq!(received, expected);
            assert_eq!(result.unwrap(), Response::Success);
        }
    }

    #[test]
    fn every_response_maps_to_its_kind() {
        let message = |kind| Response::AuthMessage {
            kind,
            text: "Password:".to_owned(),
        };
        let auth_message = |kind: &str| json!({"type": "auth_message", "auth_message_type": kind, "auth_message": "Password: "});
        let cases = [
            (auth_message("secret"), message(MessageKind::Secret)),
            (auth_message("visible"), message(MessageKind::Visible)),
            (auth_message("info"), message(MessageKind::Info)),
            (auth_message("error"), message(MessageKind::Error)),
            (
                json!({"type": "error", "error_type": "auth_error", "description": "AUTH_ERR"}),
                Response::AuthError,
            ),
            (
                json!({"type": "error", "error_type": "error", "description": "no such user"}),
                Response::Error {
                    description: "no such user".to_owned(),
                },
            ),
        ];
        for (payload, expected) in cases {
            let (_, result) = exchange_with_fake(Request::CancelSession, &payload.to_string());
            assert_eq!(result.unwrap(), expected, "{payload}");
        }
    }

    #[test]
    fn a_response_outside_the_protocol_is_an_error() {
        for payload in [
            "",
            "nonsense",
            r#"{"type":"surprise"}"#,
            r#"{"type":"auth_message","auth_message_type":"smell","auth_message":"?"}"#,
        ] {
            let (_, result) = exchange_with_fake(Request::CancelSession, payload);
            assert_eq!(
                result.unwrap_err().kind(),
                io::ErrorKind::InvalidData,
                "{payload}"
            );
        }
    }

    #[test]
    fn an_oversized_or_missing_response_is_an_error() {
        let oversized_header = (RESPONSE_LIMIT_BYTES as u32 + 1).to_ne_bytes();
        for (bytes, kind) in [
            (&oversized_header[..], io::ErrorKind::InvalidData),
            (&[][..], io::ErrorKind::UnexpectedEof),
        ] {
            let (stream, mut fake_greetd) = UnixStream::pair().unwrap();
            fake_greetd.write_all(bytes).unwrap();
            fake_greetd.shutdown(std::net::Shutdown::Write).unwrap();
            let error = Connection { stream }
                .exchange(&Request::CancelSession)
                .unwrap_err();
            assert_eq!(error.kind(), kind);
        }
    }

    #[test]
    fn a_secret_is_encoded_without_moving_its_buffer_and_never_printed() {
        let secret = Secret::new("\u{1}".repeat(40));
        let payload = encode_secret_response(&secret);
        assert_eq!(payload.len(), payload.capacity());
        assert_eq!(format!("{secret:?}"), "Secret");
    }
}
