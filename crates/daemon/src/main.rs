//! The `handfast` program. For now it does one task in the terminal.

/// Like `println!`, but goes on if nobody can read it any more. A closed
/// terminal must not keep handfast from cleaning up and ending.
macro_rules! say {
    ($($text:tt)*) => {{
        let _ = std::io::Write::write_fmt(
            &mut std::io::stdout(),
            format_args!("{}\n", format_args!($($text)*)),
        );
    }};
}

/// The same for `eprintln!`.
macro_rules! warn_user {
    ($($text:tt)*) => {{
        let _ = std::io::Write::write_fmt(
            &mut std::io::stderr(),
            format_args!("{}\n", format_args!($($text)*)),
        );
    }};
}

mod settings;
mod terminal;

use clap::{Parser, Subcommand, ValueEnum};
use etcetera::BaseStrategy;
use handfast_agent::{Agent, Browser, BrowserSettings, Model, Outcome, Session};
use handfast_policy::{Audit, Mode, Policy};
use serde::Deserialize;
use settings::{Chosen, Settings};
use std::{
    error::Error,
    num::NonZeroU32,
    path::{Path, PathBuf},
    process::ExitCode,
    time::Duration,
};
use terminal::Terminal;
use tokio_util::sync::CancellationToken;

/// After a stop, the longest wait for the task to end by itself.
const STOP_TIME: Duration = Duration::from_secs(2);
/// The longest wait for work on the desktop that has not ended. If the session
/// is not closed, accessibility stays on for the whole desktop.
const CLOSE_TIME: Duration = Duration::from_secs(6);
/// How long the browser may take to save new logins at the end. On Windows, the
/// first start of a new profile needed more than 3 seconds.
const BROWSER_TIME: Duration = Duration::from_secs(10);

#[derive(Parser)]
#[command(
    version,
    about = "An open-source desktop agent",
    after_help = "Options that are left out come from settings.toml in handfast's configuration folder."
)]
struct Arguments {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Does one task and asks here for approvals.
    Run(Box<Run>),
    /// Opens the browser that tasks use, so that you can log in to websites.
    Browser(BrowserChoice),
}

#[derive(clap::Args)]
struct BrowserChoice {
    /// The browser for web pages, if handfast does not find the right one. It
    /// must be Chromium or made from it.
    #[arg(long, env = "HANDFAST_BROWSER")]
    browser: Option<PathBuf>,
}

#[derive(clap::Args)]
struct Run {
    /// What to do, in your own words.
    task: String,
    /// How much handfast may do by itself, with all tools. Auto if nothing is set.
    #[arg(long, value_enum)]
    mode: Option<ModeName>,
    /// Where to work. The current folder if left out.
    #[arg(long)]
    directory: Option<PathBuf>,
    /// For example openai, anthropic, gemini, open_router or ollama. For other
    /// services that speak the OpenAI protocol, use openai with --url.
    #[arg(long, env = "HANDFAST_PROVIDER")]
    provider: Option<String>,
    #[arg(long, env = "HANDFAST_MODEL")]
    model: Option<String>,
    /// In place of the provider's own address.
    #[arg(long, env = "HANDFAST_URL")]
    url: Option<String>,
    /// The name of the environment variable that holds the API key. The key
    /// itself must not be an argument, because other programs can see those.
    /// `HANDFAST_API_KEY` if nothing is set.
    #[arg(long, env = "HANDFAST_KEY_VARIABLE")]
    key_variable: Option<String>,
    /// The model cannot see images. It then works without the pointer.
    #[arg(long)]
    no_images: bool,
    #[command(flatten)]
    browser: BrowserChoice,
    /// Ask after this many answers from the model. 40 if nothing is set.
    #[arg(long)]
    steps: Option<NonZeroU32>,
    /// Shorten the conversation when it has about this many tokens. It must be
    /// well below what the model can read. 100000 if nothing is set.
    #[arg(long)]
    context: Option<NonZeroU32>,
    /// Ask when the task has cost about this much. Needs both prices.
    #[arg(long)]
    spend: Option<f64>,
    /// Price of a million input tokens.
    #[arg(long)]
    input_price: Option<f64>,
    /// Price of a million input tokens from the cache. If left out, they count
    /// at the full price, and at a tenth of it for Claude models.
    #[arg(long)]
    cached_price: Option<f64>,
    /// Price of a million output tokens.
    #[arg(long)]
    output_price: Option<f64>,
}

#[derive(Clone, Copy, Default, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
enum ModeName {
    /// Reads and answers, changes nothing.
    Watch,
    /// Asks before every change.
    Ask,
    /// Asks before risky changes.
    #[default]
    Auto,
    /// Asks only for payments, messages, deletion and similar.
    Full,
}

impl From<ModeName> for Mode {
    fn from(name: ModeName) -> Self {
        match name {
            ModeName::Watch => Self::Watch,
            ModeName::Ask => Self::Ask,
            ModeName::Auto => Self::Auto,
            ModeName::Full => Self::Full,
        }
    }
}

fn main() -> ExitCode {
    let command = Arguments::parse().command;
    let result = tokio::runtime::Runtime::new()
        .map_err(Into::into)
        .and_then(|runtime| {
            let result = runtime.block_on(async {
                match command {
                    Command::Run(run) => do_task(*run).await,
                    Command::Browser(choice) => open_browser(choice).await,
                }
            });
            // Work that hangs, for example on a slow drive, must not hold up the end.
            runtime.shutdown_background();
            result
        });
    match result {
        Ok(code) => code,
        Err(error) => {
            warn_user!("handfast: {}", terminal::clean(&error.to_string()));
            ExitCode::from(1)
        }
    }
}

fn browser(program: Option<PathBuf>, data: &Path) -> Browser {
    Browser::new(BrowserSettings {
        program,
        profile: data.join("browser"),
        ..BrowserSettings::default()
    })
}

fn settings_file(folders: &impl BaseStrategy) -> PathBuf {
    folders.config_dir().join("handfast/settings.toml")
}

async fn open_browser(choice: BrowserChoice) -> Result<ExitCode, Box<dyn Error>> {
    let folders = etcetera::base_strategy::choose_native_strategy()?;
    let settings = Settings::load(&settings_file(&folders))?;
    let program = settings.browser(choice);
    let browser = browser(program, &folders.data_dir().join("handfast"));
    say!("Log in to the websites that handfast may use, then close the browser.");
    let hidden: Vec<_> = settings
        .key_variables()
        .into_iter()
        .map(Into::into)
        .collect();
    tokio::select! {
        result = browser.open_for_user(&hidden) => result?,
        result = stop_signal() => result?,
    }
    Ok(ExitCode::SUCCESS)
}

async fn do_task(run: Run) -> Result<ExitCode, Box<dyn Error>> {
    let home = etcetera::home_dir()?;
    let folders = etcetera::base_strategy::choose_native_strategy()?;
    let file = settings_file(&folders);
    let settings = Settings::load(&file)?;
    let Chosen {
        connection,
        key_variable,
        modes,
        steps,
        context,
        checker,
    } = settings.choose(&run, &file)?;
    let data = folders.data_dir().join("handfast");
    std::fs::create_dir_all(&data)?;
    let own = vec![
        data.clone(),
        folders.config_dir().join("handfast"),
        folders.cache_dir().join("handfast"),
        // It can be a link to somewhere else.
        file.clone(),
    ];

    let checker_key = checker.as_ref().and_then(|checker| checker.key.as_ref());
    let secrets = connection.key.iter().chain(checker_key).cloned().collect();
    let audit = Audit::open(&data.join("audit.jsonl"), secrets)?;
    let policy = Policy::new(modes, home.clone(), own, audit)?;
    let model = Model::new(connection)?;
    let checker = checker.map(Model::new).transpose()?;
    let directory = match run.directory {
        Some(directory) => directory.canonicalize()?,
        None => std::env::current_dir()?,
    };

    let browser = browser(settings.browser(run.browser), &data);
    let desktop = Session::new(Box::new(move || handfast_desktop::open(&data)));
    let stop = CancellationToken::new();
    let user = Terminal::new(stop.clone());
    let agent = Agent {
        model: &model,
        checker: checker.as_ref(),
        policy: &policy,
        user: &user,
        home,
        directory,
        steps,
        context,
        secret_variables: {
            let mut names = settings.key_variables();
            names.push(key_variable);
            names.into_iter().map(Into::into).collect()
        },
        desktop: &desktop,
        browser: &browser,
    };
    let signals = stop.clone();
    tokio::spawn(async move {
        if stop_signal().await.is_ok() {
            signals.cancel();
        }
    });
    let late = async {
        stop.cancelled().await;
        tokio::time::sleep(STOP_TIME).await;
    };
    let outcome = tokio::select! {
        outcome = agent.run(&run.task, &stop) => outcome,
        () = late => Ok(Outcome::Stopped),
    };
    // After a stop, pages must not go on with anything.
    let time = if stop.is_cancelled() {
        Duration::ZERO
    } else {
        BROWSER_TIME
    };
    if !browser.close(time).await && !stop.is_cancelled() {
        warn_user!("handfast: the browser did not end in time, so new logins may be lost.");
    }
    let code = outcome.map(|outcome| report(&outcome));
    // Also after an error, so before that is returned.
    let session = desktop.clone();
    let closing = tokio::task::spawn_blocking(move || session.close(CLOSE_TIME));
    let closed = tokio::time::timeout(CLOSE_TIME * 2, closing).await;
    if !matches!(closed, Ok(Ok(true))) {
        warn_user!(
            "handfast: the desktop session did not close, so accessibility may still be on."
        );
    }
    Ok(code?)
}

/// Shows how it ended. The model's last answer is on the screen already.
fn report(outcome: &Outcome) -> ExitCode {
    let (text, code) = match outcome {
        Outcome::Done(_) => ("Done, and the model looked at the result.".into(), 0),
        Outcome::Answered(_) => ("Nothing was changed.".into(), 0),
        Outcome::Unchecked(_) => (
            "The model says it is done, but that is not confirmed.".into(),
            2,
        ),
        Outcome::GaveUp(reason) => (format!("Not done. {}", terminal::clean(reason)), 1),
        Outcome::Stopped => ("Stopped.".into(), 130),
    };
    say!("\n{text}");
    ExitCode::from(code)
}

/// Waits until the user or the system wants this program to end.
#[cfg(unix)]
async fn stop_signal() -> std::io::Result<()> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut hang_up = signal(SignalKind::hangup())?;
    tokio::select! {
        _ = interrupt.recv() => {}
        _ = terminate.recv() => {}
        _ = hang_up.recv() => {}
    }
    Ok(())
}

#[cfg(windows)]
async fn stop_signal() -> std::io::Result<()> {
    use tokio::signal::windows;
    let mut interrupt = windows::ctrl_c()?;
    let mut end = windows::ctrl_break()?;
    let mut close = windows::ctrl_close()?;
    tokio::select! {
        _ = interrupt.recv() => {}
        _ = end.recv() => {}
        _ = close.recv() => {}
    }
    Ok(())
}
