//! The connection to a language model.

use crate::{Error, Result};
pub use genai::adapter::AdapterKind as Provider;
use genai::{
    Client,
    chat::{ChatRequest, ChatResponse, Usage},
    resolver::{AuthData, Endpoint},
    webc,
};
use handfast_policy::Tokens;
use std::time::Duration;

/// Longest wait for one answer.
const ANSWER_TIME: Duration = Duration::from_secs(300);
/// Pauses before trying again after an error that may go away.
const RETRIES: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(5)];
/// How often to wait for one answer as long as the provider says, and the
/// longest of these waits. A used up day would take hours.
const MOST_WAITS: u32 = 5;
const LONGEST_WAIT: Duration = Duration::from_secs(60);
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

/// What putting text into the cache costs, compared with only reading it. This
/// is the price at Anthropic and OpenAI for the shortest time.
const CACHE_WRITE: f64 = 1.25;
/// What reading from the cache costs at Anthropic, compared with the full price.
const CLAUDE_CACHE_READ: f64 = 0.1;

/// What a task may cost. The provider's own numbers can differ.
#[derive(Clone, Copy, Debug)]
pub struct Budget {
    /// Price of a million input tokens.
    pub input: f64,
    /// Price of a million input tokens from the cache. If it is not known, they
    /// count at the full price, except for Claude models.
    pub cached: Option<f64>,
    /// Price of a million output tokens.
    pub output: f64,
    /// Asks the user when a task reaches this.
    pub limit: f64,
}

impl Budget {
    fn cost(&self, tokens: &Tokens, claude: bool) -> f64 {
        let cached = self.cached.unwrap_or(if claude {
            self.input * CLAUDE_CACHE_READ
        } else {
            self.input
        });
        let full = tokens
            .input
            .saturating_sub(tokens.cached)
            .saturating_sub(tokens.written);
        (f64::from(full) * self.input
            + f64::from(tokens.cached) * cached
            + f64::from(tokens.written) * self.input * CACHE_WRITE
            + f64::from(tokens.output) * self.output)
            / 1e6
    }
}

/// `None` if the provider did not say how much was used.
pub(crate) fn tokens(usage: &Usage) -> Option<Tokens> {
    let count = |number: Option<i32>| number.and_then(|number| u32::try_from(number).ok());
    let details = usage.prompt_tokens_details.as_ref();
    Some(Tokens {
        // `genai` counts the cached parts in this for every provider.
        input: count(usage.prompt_tokens)?,
        cached: count(details.and_then(|details| details.cached_tokens)).unwrap_or(0),
        written: count(details.and_then(|details| details.cache_creation_tokens)).unwrap_or(0),
        output: count(usage.completion_tokens)?,
    })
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

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn sees_images(&self) -> bool {
        self.images
    }

    pub(crate) fn budget(&self) -> Option<&Budget> {
        self.budget.as_ref()
    }

    /// Whether this is a Claude model, also through another service.
    pub(crate) fn is_claude(&self) -> bool {
        self.name.to_lowercase().contains("claude")
    }

    /// What an answer cost, if there is a budget.
    pub(crate) fn cost(&self, tokens: &Tokens) -> Option<f64> {
        let budget = self.budget.as_ref()?;
        Some(budget.cost(tokens, self.is_claude()))
    }

    /// Asks the model, and tries again if the error may go away.
    pub(crate) async fn ask(&self, chat: &ChatRequest) -> Result<ChatResponse> {
        let mut pauses = RETRIES.iter();
        let mut waits = 0;
        loop {
            let answer = self.client.exec_chat(&self.name, chat.clone(), None);
            let error = match tokio::time::timeout(ANSWER_TIME, answer).await {
                Ok(Ok(answer)) => return Ok(answer),
                Ok(Err(error)) => error,
                Err(_) => return Err(Error::Model("the model did not answer in time".into())),
            };
            let pause = match told_to_wait(&error) {
                Some(wait) => {
                    waits += 1;
                    // It counts whole seconds, so it can be a little too short.
                    (waits <= MOST_WAITS && wait <= LONGEST_WAIT)
                        .then(|| wait + Duration::from_secs(1))
                }
                None if may_go_away(&error) => pauses.next().copied(),
                None => None,
            };
            match pause {
                Some(pause) => tokio::time::sleep(pause).await,
                None if too_long(&error) => return Err(Error::TooLong(explain(&error))),
                None => return Err(Error::Model(explain(&error))),
            }
        }
    }
}

/// How long the provider wants a pause, for example because of a limit for each
/// minute.
fn told_to_wait(error: &genai::Error) -> Option<Duration> {
    let genai::Error::WebModelCall { webc_error, .. } = error else {
        return None;
    };
    if !matches!(webc_error.status()?.as_u16(), 429 | 503) {
        return None;
    }
    let seconds = webc_error.headers()?.get("retry-after")?.to_str().ok()?;
    seconds.trim().parse().ok().map(Duration::from_secs)
}

/// Whether the request has more text than the model or the plan allows.
fn too_long(error: &genai::Error) -> bool {
    let genai::Error::WebModelCall {
        webc_error: webc::Error::ResponseFailedStatus { status, body, .. },
        ..
    } = error
    else {
        return false;
    };
    let says = |words: &str| body.to_lowercase().contains(words);
    status.as_u16() == 413
        || (status.as_u16() == 400
            && (says("context_length_exceeded")
                || says("maximum context length")
                || says("prompt is too long")))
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_cache_has_its_own_prices() {
        let mut budget = Budget {
            input: 10.0,
            cached: None,
            output: 50.0,
            limit: 1.0,
        };
        let tokens = Tokens {
            input: 1_000_000,
            cached: 600_000,
            written: 200_000,
            output: 100_000,
        };
        let near = |cost: f64, expected: f64| assert!((cost - expected).abs() < 1e-9, "{cost}");
        // 2.0 at the full price, 2.5 written, 5.0 output, and the cached part.
        near(budget.cost(&tokens, true), 9.5 + 0.6);
        near(budget.cost(&tokens, false), 9.5 + 6.0);
        budget.cached = Some(2.0);
        near(budget.cost(&tokens, true), 9.5 + 1.2);
    }

    #[test]
    fn missing_numbers_are_not_zero() {
        assert_eq!(tokens(&Usage::default()), None);
        let usage = Usage {
            prompt_tokens: Some(7),
            completion_tokens: Some(3),
            ..Usage::default()
        };
        let counted = tokens(&usage).unwrap();
        assert_eq!((counted.input, counted.cached, counted.output), (7, 0, 3));
    }
}
