//! The settings file. Only the user's own one is read, never one from a project.

use crate::{BrowserChoice, ModeName, Run};
use handfast_agent::{Budget, Connection, Provider};
use handfast_policy::Modes;
use serde::Deserialize;
use std::{
    io::ErrorKind,
    num::NonZeroU32,
    path::{Path, PathBuf},
};

pub const KEY_VARIABLE: &str = "HANDFAST_API_KEY";
const STEPS: u32 = 40;
const CONTEXT: u32 = 100_000;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Settings {
    model: ModelSettings,
    /// A second model that checks the work. Without this part there is none.
    checker: Option<ModelSettings>,
    limits: Limits,
    modes: ModeSettings,
    browser: BrowserProgram,
}

/// Everything here belongs together, so parts of it are not used for another
/// service or model, see [`Settings::choose`].
#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct ModelSettings {
    provider: Option<String>,
    name: Option<String>,
    url: Option<String>,
    key_variable: Option<String>,
    images: Option<bool>,
    input_price: Option<f64>,
    cached_price: Option<f64>,
    output_price: Option<f64>,
    /// How long a conversation with it may get, in tokens.
    context: Option<NonZeroU32>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct Limits {
    steps: Option<NonZeroU32>,
    spend: Option<f64>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct ModeSettings {
    shell: ModeName,
    files: ModeName,
    browser: ModeName,
    desktop: ModeName,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct BrowserProgram {
    program: Option<PathBuf>,
}

/// What a task runs with.
pub struct Chosen {
    pub connection: Connection,
    pub key_variable: String,
    pub modes: Modes,
    pub steps: u32,
    pub context: usize,
    pub checker: Option<Connection>,
}

impl Settings {
    /// Without a file, everything has its default.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
        };
        // The error itself would also show the line, and a key could be in it.
        toml::from_str(&text).map_err(|error| {
            let before = error.span().and_then(|span| text.get(..span.start));
            let line = before.map_or(1, |before| before.matches('\n').count() + 1);
            format!("{}, line {line}: {}", path.display(), error.message())
        })
    }

    pub fn browser(&self, choice: BrowserChoice) -> Option<PathBuf> {
        choice.browser.or_else(|| self.browser.program.clone())
    }

    /// The variables that hold keys, as far as this file knows them.
    pub fn key_variables(&self) -> Vec<String> {
        let checker = self.checker.as_ref();
        let checker = checker.and_then(|checker| checker.key_variable.clone());
        let own = self.model.key_variable.clone();
        let own = own.into_iter().chain(checker);
        [KEY_VARIABLE.into()].into_iter().chain(own).collect()
    }

    /// Options and environment variables come before the file. `path` is only
    /// for messages.
    pub fn choose(&self, run: &Run, path: &Path) -> Result<Chosen, String> {
        let differs =
            |given: &Option<String>, own: &Option<String>| given.is_some() && given != own;
        // Otherwise the key of one service could go to the address of another,
        // and a limit would count with the wrong prices.
        let own = self.model.clone();
        let file = if differs(&run.provider, &own.provider) {
            ModelSettings::default()
        } else if differs(&run.url, &own.url) {
            ModelSettings {
                provider: own.provider,
                name: own.name,
                ..ModelSettings::default()
            }
        } else if differs(&run.model, &own.name) {
            ModelSettings {
                images: None,
                input_price: None,
                cached_price: None,
                output_price: None,
                context: None,
                ..own
            }
        } else {
            own
        };
        let missing = |what: &str, option: &str| {
            let path = path.display();
            format!("no {what} is set. Use {option}, or set it under [model] in {path}")
        };
        let name = run.provider.clone().or(file.provider);
        let name = name.ok_or_else(|| missing("provider", "--provider"))?;
        let provider = Provider::from_lower_str(&name)
            .ok_or_else(|| format!("there is no provider called {name}"))?;
        let model = run.model.clone().or(file.name);
        let model = model.ok_or_else(|| missing("model", "--model"))?;
        let key_variable = run.key_variable.clone().or(file.key_variable);
        let key_variable = key_variable.unwrap_or_else(|| KEY_VARIABLE.into());

        let budget = budget(
            run.spend.or(self.limits.spend),
            run.input_price.or(file.input_price),
            run.cached_price.or(file.cached_price),
            run.output_price.or(file.output_price),
        )?;
        if budget.is_none()
            && (run.input_price.is_some()
                || run.cached_price.is_some()
                || run.output_price.is_some())
        {
            return Err("prices are only used with a spending limit, so --spend is missing".into());
        }
        let url = run.url.clone().or(file.url);
        let limit = run.spend.or(self.limits.spend);
        let checker = self.checker.as_ref().map(|checker| {
            // Another service must not get this key.
            let same = checker.provider.as_ref() == Some(&name) && checker.url == url;
            checker_connection(checker, same.then_some(key_variable.as_str()), limit)
                .map_err(|error| format!("[checker] in {}: {error}", path.display()))
        });
        Ok(Chosen {
            checker: checker.transpose()?,
            connection: Connection {
                provider,
                url,
                key: std::env::var(&key_variable).ok(),
                model,
                images: !run.no_images && file.images.unwrap_or(true),
                budget,
            },
            key_variable,
            modes: match run.mode {
                Some(mode) => Modes::from(mode),
                None => Modes {
                    shell: self.modes.shell.into(),
                    files: self.modes.files.into(),
                    browser: self.modes.browser.into(),
                    desktop: self.modes.desktop.into(),
                },
            },
            context: run
                .context
                .or(file.context)
                .map_or(CONTEXT, NonZeroU32::get) as usize,
            steps: run
                .steps
                .or(self.limits.steps)
                .map_or(STEPS, NonZeroU32::get),
        })
    }
}

/// `shared` names the variable with the key of the main model, if it is for the
/// same service.
fn checker_connection(
    checker: &ModelSettings,
    shared: Option<&str>,
    limit: Option<f64>,
) -> Result<Connection, String> {
    let checker = checker.clone();
    if checker.context.is_some() {
        return Err("context is only for the main model".into());
    }
    let name = checker.provider.ok_or("no provider is set")?;
    let key = checker.key_variable.as_deref().or(shared);
    Ok(Connection {
        provider: Provider::from_lower_str(&name)
            .ok_or_else(|| format!("there is no provider called {name}"))?,
        url: checker.url,
        key: key.and_then(|variable| std::env::var(variable).ok()),
        model: checker.name.ok_or("no name is set")?,
        images: checker.images.unwrap_or(true),
        budget: budget(
            limit,
            checker.input_price,
            checker.cached_price,
            checker.output_price,
        )?,
    })
}

/// A limit that cannot be counted is an error, not a task without a limit.
fn budget(
    limit: Option<f64>,
    input: Option<f64>,
    cached: Option<f64>,
    output: Option<f64>,
) -> Result<Option<Budget>, String> {
    let numbers = [limit, input, cached, output];
    if numbers.iter().flatten().any(|n| !n.is_finite() || *n < 0.0) {
        return Err("prices and the spending limit must be numbers from 0 up".into());
    }
    match (limit, input, output) {
        (None, ..) => Ok(None),
        (Some(limit), Some(input), Some(output)) => Ok(Some(Budget {
            input,
            cached,
            output,
            limit,
        })),
        _ => {
            Err("a spending limit needs the input price and the output price of this model".into())
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use clap::Parser;
    use handfast_policy::Mode;

    const FILE: &str = r#"
        [model]
        provider = "openai"
        name = "small"
        url = "http://127.0.0.1:1/v1"
        key_variable = "MY_KEY"
        images = false
        input_price = 1.0
        output_price = 2.0
        context = 9000

        [limits]
        steps = 7
        spend = 0.5

        [modes]
        shell = "watch"
        browser = "full"
    "#;

    /// `options` are the arguments after the task.
    fn choose(file: &str, options: &str) -> Result<Chosen, String> {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("settings.toml");
        std::fs::write(&path, file).unwrap();
        let settings = Settings::load(&path)?;
        let line = ["handfast", "run", "task"].into_iter();
        let crate::Command::Run(run) =
            crate::Arguments::parse_from(line.chain(options.split_whitespace())).command
        else {
            unreachable!()
        };
        settings.choose(&run, &path)
    }

    #[test]
    fn the_file_is_used_and_options_come_first() {
        let chosen = choose(FILE, "").unwrap();
        assert_eq!(chosen.connection.model, "small");
        assert_eq!(chosen.key_variable, "MY_KEY");
        assert!(!chosen.connection.images && chosen.steps == 7);
        assert_eq!(chosen.context, 9000);
        assert!(chosen.connection.budget.is_some_and(|b| b.limit == 0.5));
        let modes = Modes {
            shell: Mode::Watch,
            browser: Mode::Full,
            ..Modes::default()
        };
        assert_eq!(chosen.modes, modes);

        let chosen = choose(FILE, "--steps 3 --mode ask --spend 2").unwrap();
        assert!(chosen.steps == 3 && chosen.modes == Mode::Ask.into());
        assert!(chosen.connection.budget.is_some_and(|b| b.limit == 2.0));
    }

    #[test]
    fn nothing_carries_over_to_another_service() {
        let chosen = |options| choose(&FILE.replace("spend = 0.5", ""), options).unwrap();
        let service = chosen("--provider anthropic --model big");
        assert_eq!(service.connection.url, None);
        assert_eq!(service.key_variable, KEY_VARIABLE);
        assert!(service.connection.images);
        let address = chosen("--url http://127.0.0.1:2/v1");
        assert_eq!(address.key_variable, KEY_VARIABLE);
        // Another model of the same service has the same address and key.
        let model = chosen("--model big");
        assert_eq!(
            model.connection.url.as_deref(),
            Some("http://127.0.0.1:1/v1")
        );
        assert_eq!(model.key_variable, "MY_KEY");
        // The prices are not known, so the limit cannot be kept.
        assert!(choose(FILE, "--model big").is_err_and(|e| e.contains("price")));
        assert!(choose(FILE, "--model big --input-price 1 --output-price 1").is_ok());
        // A provider alone does not say which model.
        assert!(choose(FILE, "--provider gemini").is_err_and(|e| e.contains("--model")));
    }

    #[test]
    fn the_checker_gets_no_key_of_another_service() {
        // Set for every test run by Cargo.
        let main = FILE.replace("MY_KEY", "CARGO_PKG_NAME");
        let checker = |lines: &str| choose(&format!("{main}\n[checker]\n{lines}"), "");
        let priced = "name = \"second\"\ninput_price = 1.0\noutput_price = 1.0";
        let key = |service: &str| {
            let chosen = checker(&format!("{service}\n{priced}")).unwrap();
            chosen.checker.unwrap().key
        };
        let url = "url = \"http://127.0.0.1:1/v1\"";
        assert!(key(&format!("provider = \"openai\"\n{url}")).is_some());
        assert_eq!(key("provider = \"openai\""), None);
        assert_eq!(key("provider = \"anthropic\""), None);
        assert_eq!(key(&format!("provider = \"gemini\"\n{url}")), None);
        assert!(key("provider = \"anthropic\"\nkey_variable = \"CARGO_PKG_VERSION\"").is_some());

        assert!(choose(FILE, "").unwrap().checker.is_none());
        let error = |lines: &str| checker(lines).err().unwrap();
        assert!(error("name = \"second\"").contains("[checker]"));
        // The limit counts the checker too, so its prices must be known.
        assert!(error("provider = \"openai\"\nname = \"second\"").contains("price"));
        let context = format!("provider = \"openai\"\n{priced}\ncontext = 5");
        assert!(error(&context).contains("context"));
    }

    #[test]
    fn mistakes_are_named() {
        let error = |file: &str| choose(file, "").err().unwrap();
        let unknown = error("[limits]\nstep = 3");
        assert!(
            unknown.contains("`step`") && unknown.contains("line 2"),
            "{unknown}"
        );
        // There is no setting for the always-ask list, and none for keys.
        let key = error("[model]\nkey = \"very-private\"");
        assert!(
            key.contains("`key`") && !key.contains("very-private"),
            "{key}"
        );
        for file in [
            "always_ask = false",
            "[policy]\nalways_ask = []",
            "[modes]\nmcp = \"full\"",
            "[modes]\nshell = \"free\"",
            "[limits]\nsteps = 0",
        ] {
            assert!(error(file).contains("line"), "{file}");
        }
        assert!(error(&FILE.replace("0.5", "nan")).contains("numbers"));
        assert!(error(&FILE.replace("0.5", "-1.0")).contains("numbers"));
        assert!(error("").contains("--provider"));
    }
}
