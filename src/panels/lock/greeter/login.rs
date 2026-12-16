use crate::panels::lock::Question;
use crate::platform::greeter::greetd::{MessageKind, Request, Response, Secret};
use crate::platform::greeter::sessions::WaylandSession;

#[derive(Debug, PartialEq)]
pub(super) enum Action {
    Send(Request),
    Ask(Question),
    Authenticated,
    Rejected,
    Canceled,
    Started,
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Authenticating,
    Starting,
    Rejecting,
    Canceling,
}

pub(super) struct Conversation {
    stage: Stage,
    password: Option<Secret>,
    infos: Vec<String>,
    errors: Vec<String>,
}

impl Conversation {
    pub(super) fn start(username: &str, password: Secret) -> (Self, Request) {
        let conversation = Conversation {
            stage: Stage::Authenticating,
            password: Some(password),
            infos: Vec::new(),
            errors: Vec::new(),
        };
        let request = Request::CreateSession {
            username: username.to_owned(),
        };
        (conversation, request)
    }

    pub(super) fn answer(&mut self, answer: Secret) -> Request {
        self.infos.clear();
        self.errors.clear();
        Request::PostAuthMessageResponse {
            response: Some(answer),
        }
    }

    pub(super) fn cancel(&mut self) -> Request {
        self.end(Stage::Canceling)
    }

    fn end(&mut self, stage: Stage) -> Request {
        self.stage = stage;
        self.password = None;
        Request::CancelSession
    }

    pub(super) fn start_session(&mut self, session: WaylandSession) -> Request {
        self.stage = Stage::Starting;
        self.password = None;
        Request::StartSession {
            command: session.command,
            environment: session.environment,
        }
    }

    pub(super) fn handle(&mut self, response: Response) -> Action {
        match (self.stage, response) {
            (Stage::Rejecting, _) => Action::Rejected,
            (Stage::Canceling, _) => Action::Canceled,
            (Stage::Authenticating, Response::Success) => Action::Authenticated,
            (Stage::Starting, Response::Success) => Action::Started,
            (Stage::Authenticating, Response::AuthMessage { kind, text }) => {
                self.handle_message(kind, text)
            }
            (Stage::Starting, Response::AuthMessage { .. }) | (_, Response::AuthError) => {
                Action::Send(self.end(Stage::Rejecting))
            }
            (_, Response::Error { description }) => {
                push_text(&mut self.errors, description);
                Action::Send(self.end(Stage::Rejecting))
            }
        }
    }

    fn handle_message(&mut self, kind: MessageKind, text: String) -> Action {
        match kind {
            MessageKind::Info => push_text(&mut self.infos, text),
            MessageKind::Error => push_text(&mut self.errors, text),
            MessageKind::Visible => {
                return Action::Ask(Question {
                    text,
                    is_secret: false,
                });
            }
            MessageKind::Secret => {
                return match self.password.take() {
                    Some(password) => Action::Send(Request::PostAuthMessageResponse {
                        response: Some(password),
                    }),
                    None => Action::Ask(Question {
                        text,
                        is_secret: true,
                    }),
                };
            }
        }
        Action::Send(Request::PostAuthMessageResponse { response: None })
    }

    pub(super) fn info_text(&self) -> Option<String> {
        join_lines(&self.infos)
    }

    pub(super) fn error_text(&self) -> Option<String> {
        join_lines(&self.errors)
    }
}

fn push_text(texts: &mut Vec<String>, text: String) {
    if !text.is_empty() {
        texts.push(text);
    }
}

fn join_lines(lines: &[String]) -> Option<String> {
    (!lines.is_empty()).then(|| lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_secret(text: &str) -> Secret {
        Secret::new(text.to_owned())
    }

    fn create_message(kind: MessageKind, text: &str) -> Response {
        Response::AuthMessage {
            kind,
            text: text.to_owned(),
        }
    }

    fn create_response_action(response: Option<&str>) -> Action {
        Action::Send(Request::PostAuthMessageResponse {
            response: response.map(create_secret),
        })
    }

    fn create_session() -> WaylandSession {
        WaylandSession {
            command: vec!["start-hyprland".to_owned()],
            environment: Vec::new(),
        }
    }

    #[test]
    fn one_password_opens_the_session() {
        let (mut conversation, request) = Conversation::start("mia", create_secret("hunter2"));
        assert_eq!(
            request,
            Request::CreateSession {
                username: "mia".to_owned()
            }
        );
        assert_eq!(
            conversation.handle(create_message(MessageKind::Secret, "Password:")),
            create_response_action(Some("hunter2"))
        );
        assert_eq!(
            conversation.handle(Response::Success),
            Action::Authenticated
        );
        assert_eq!(
            conversation.start_session(create_session()),
            Request::StartSession {
                command: vec!["start-hyprland".to_owned()],
                environment: Vec::new(),
            }
        );
        assert_eq!(conversation.handle(Response::Success), Action::Started);
    }

    #[test]
    fn a_second_secret_is_asked_with_what_came_before_it() {
        let (mut conversation, _) = Conversation::start("mia", create_secret("new"));
        assert_eq!(
            conversation.handle(create_message(MessageKind::Secret, "Password:")),
            create_response_action(Some("new"))
        );
        assert_eq!(
            conversation.handle(create_message(
                MessageKind::Info,
                "The password was changed."
            )),
            create_response_action(None)
        );
        assert_eq!(
            conversation.handle(create_message(
                MessageKind::Error,
                "The home stayed locked."
            )),
            create_response_action(None)
        );
        assert_eq!(
            conversation.handle(create_message(MessageKind::Secret, "Previous password:")),
            Action::Ask(Question {
                text: "Previous password:".to_owned(),
                is_secret: true,
            })
        );
        assert_eq!(
            conversation.info_text().as_deref(),
            Some("The password was changed.")
        );
        assert_eq!(
            conversation.error_text().as_deref(),
            Some("The home stayed locked.")
        );
        assert_eq!(
            Action::Send(conversation.answer(create_secret("old"))),
            create_response_action(Some("old"))
        );
        assert_eq!(conversation.info_text(), None);
        assert_eq!(conversation.error_text(), None);
        assert_eq!(
            conversation.handle(Response::Success),
            Action::Authenticated
        );
    }

    #[test]
    fn a_visible_question_never_gets_the_password() {
        let (mut conversation, _) = Conversation::start("mia", create_secret("hunter2"));
        assert_eq!(
            conversation.handle(create_message(MessageKind::Visible, "Token:")),
            Action::Ask(Question {
                text: "Token:".to_owned(),
                is_secret: false,
            })
        );
        assert_eq!(
            Action::Send(conversation.answer(create_secret("123456"))),
            create_response_action(Some("123456"))
        );
        assert_eq!(
            conversation.handle(create_message(MessageKind::Secret, "Password:")),
            create_response_action(Some("hunter2"))
        );
    }

    #[test]
    fn a_failure_cancels_the_attempt_before_it_is_rejected() {
        let cases = [
            (Response::AuthError, "Account locked"),
            (
                Response::Error {
                    description: "no such user".to_owned(),
                },
                "Account locked\nno such user",
            ),
        ];
        for (response, error_text) in cases {
            let (mut conversation, _) = Conversation::start("mia", create_secret("wrong"));
            conversation.handle(create_message(MessageKind::Error, "Account locked"));
            assert_eq!(
                conversation.handle(response),
                Action::Send(Request::CancelSession)
            );
            assert_eq!(conversation.handle(Response::Success), Action::Rejected);
            assert_eq!(conversation.error_text().as_deref(), Some(error_text));
        }
    }

    #[test]
    fn a_question_left_by_the_user_is_canceled_without_a_failure() {
        let (mut conversation, _) = Conversation::start("mia", create_secret("hunter2"));
        conversation.handle(create_message(MessageKind::Visible, "Token:"));
        assert_eq!(conversation.cancel(), Request::CancelSession);
        assert_eq!(conversation.handle(Response::Success), Action::Canceled);
    }

    #[test]
    fn a_session_that_does_not_start_is_rejected() {
        let (mut conversation, _) = Conversation::start("mia", create_secret("hunter2"));
        assert_eq!(
            conversation.handle(Response::Success),
            Action::Authenticated
        );
        conversation.start_session(create_session());
        assert_eq!(
            conversation.handle(Response::Error {
                description: "session is not ready".to_owned(),
            }),
            Action::Send(Request::CancelSession)
        );
        assert_eq!(conversation.handle(Response::Success), Action::Rejected);
        assert_eq!(
            conversation.error_text().as_deref(),
            Some("session is not ready")
        );
    }
}
