//! The connection to a language model.

use crate::{Error, Result};
pub use genai::adapter::AdapterKind as Provider;
use genai::{
    Client,
    chat::{ChatRequest, ChatResponse, Usage},
    resolver::{AuthData, Endpoint},
    webc,
};
use std::time::Duration;

/// Longest wait for one answer.
const ANSWER_TIME: Duration = Duration::from_secs(300);
/// Pauses before trying again after an error that may go away.
const RETRIES: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(5)];
/// Errors can contain the whole request.
const LONGEST_ERROR: usize = 600;

/// Which model to use, and where.
pub struct Connection {
    /// For any other service that speaks the OpenAI protocol, use
    /// [`Provider::OpenAI`] and set `url`.
    pub provider: Provider,
    /// In place of the provider's own address, such as `http://localhost:1234/v1`.
    pub url: Option<String>,
    pub key: Option<String>,
    pub model: String,
    /// Whether the model can see images. If not, it cannot use the pointer.
    pub images: bool,
    pub budget: Option<Budget>,
}

/// What a task may cost. The provider's own numbers can differ, because this
/// counts cached text at the full price.
#[derive(Clone, Copy, Debug)]
pub struct Budget {
    /// Price of a million input tokens.
    pub input: f64,
    /// Price of a million output tokens.
    pub output: f64,
    /// Asks the user when a task reaches this.
    pub limit: f64,
}

impl Budget {
    /// `None` if the provider did not say how much was used.
    pub(crate) fn cost(&self, usage: &Usage) -> Option<f64> {
        let input = f64::from(usage.prompt_tokens?);
        let output = f64::from(usage.completion_tokens?);
        Some((input * self.input + output * self.output) / 1e6)
    }
}

pub struct Model {
    client: Client,
    name: String,
    images: bool,
    budget: Option<Budget>,
}

impl Model {
    pub fn new(connection: Connection) -> Result<Self> {
        let Connection {
            provider,
            url,
            key,
            model,
            images,
            budget,
        } = connection;
        // Local servers need no key, but the protocol has a place for one.
        let key = key.or_else(|| url.as_ref().map(|_| "none".into()));
        let mut client = Client::builder().with_adapter_kind(provider);
        if let Some(key) = key {
            client =
                client.with_auth_resolver_fn(move |_| Ok(Some(AuthData::from_single(key.clone()))));
        }
        if let Some(url) = url {
            // Without the last slash, the last part of the path would be lost.
            let url = Endpoint::from_owned(format!("{}/", url.trim_end_matches('/')));
            client =
                client.with_service_target_resolver_fn(move |mut target: genai::ServiceTarget| {
                    target.endpoint = url.clone();
                    Ok(target)
                });
        }
        Ok(Self {
            client: client
                .build()
                .map_err(|error| Error::Setup(error.to_string()))?,
            name: model,
            images,
            budget,
        })
    }

    pub(crate) fn sees_images(&self) -> bool {
        self.images
    }

    pub(crate) fn budget(&self) -> Option<&Budget> {
        self.budget.as_ref()
    }

    /// Asks the model, and tries again if the error may go away.
    pub(crate) async fn ask(
        &self,
        chat: &ChatRequest,
    ) -> std::result::Result<ChatResponse, String> {
        let mut pauses = RETRIES.iter();
        loop {
            let answer = self.client.exec_chat(&self.name, chat.clone(), None);
            let error = match tokio::time::timeout(ANSWER_TIME, answer).await {
                Ok(Ok(answer)) => return Ok(answer),
                Ok(Err(error)) => error,
                Err(_) => return Err("the model did not answer in time".into()),
            };
            match pauses.next() {
                Some(pause) if may_go_away(&error) => tokio::time::sleep(*pause).await,
                _ => return Err(explain(&error)),
            }
        }
    }
}

fn may_go_away(error: &genai::Error) -> bool {
    let genai::Error::WebModelCall { webc_error, .. } = error else {
        return false;
    };
    match webc_error {
        webc::Error::ResponseFailedStatus { status, .. } => {
            matches!(status.as_u16(), 408 | 429) || status.is_server_error()
        }
        webc::Error::Reqwest(_) => true,
        _ => false,
    }
}

fn explain(error: &genai::Error) -> String {
    let text = match error {
        genai::Error::WebModelCall { webc_error, .. } => webc_error.to_string(),
        genai::Error::ChatResponseGeneration { cause, .. } => cause.clone(),
        error => error.to_string(),
    };
    let short: String = text.chars().take(LONGEST_ERROR).collect();
    format!("the model could not answer: {short}")
}
