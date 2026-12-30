//! The `handfast` program. For now it does one task in the terminal.

mod terminal;

use clap::{Parser, Subcommand, ValueEnum};
use etcetera::BaseStrategy;
use handfast_agent::{
    Agent, Browser, BrowserSettings, Budget, Connection, Model, Outcome, Provider, Session,
};
use handfast_policy::{Audit, Mode, Policy};
use std::{
    error::Error,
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
#[command(version, about = "An open-source desktop agent")]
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
    /// How much handfast may do by itself.
    #[arg(long, value_enum, default_value_t = ModeName::Auto)]
    mode: ModeName,
    /// Where to work. The current folder if left out.
    #[arg(long)]
    directory: Option<PathBuf>,
    /// For example openai, anthropic, gemini, open_router or ollama. For other
    /// services that speak the OpenAI protocol, use openai with --url.
    #[arg(long, env = "HANDFAST_PROVIDER")]
    provider: String,
    #[arg(long, env = "HANDFAST_MODEL")]
    model: String,
    /// In place of the provider's own address.
    #[arg(long, env = "HANDFAST_URL")]
    url: Option<String>,
    /// The name of the environment variable that holds the API key. The key
    /// itself must not be an argument, because other programs can see those.
    #[arg(
        long,
        env = "HANDFAST_KEY_VARIABLE",
        default_value = "HANDFAST_API_KEY"
    )]
    key_variable: String,
    /// The model cannot see images. It then works without the pointer.
    #[arg(long)]
    no_images: bool,
    #[command(flatten)]
    browser: BrowserChoice,
    /// Ask after this many answers from the model.
    #[arg(long, default_value_t = 40, value_parser = clap::value_parser!(u32).range(1..))]
    steps: u32,
    /// Ask when the task has cost about this much. Needs both prices.
    #[arg(long, requires = "input_price", requires = "output_price")]
    spend: Option<f64>,
    /// Price of a million input tokens.
    #[arg(long, requires = "spend")]
    input_price: Option<f64>,
    /// Price of a million input tokens from the cache. If left out, they count
    /// at the full price, and at a tenth of it for Claude models.
    #[arg(long, requires = "spend")]
    cached_price: Option<f64>,
    /// Price of a million output tokens.
    #[arg(long, requires = "spend")]
    output_price: Option<f64>,
}

#[derive(Clone, Copy, ValueEnum)]
enum ModeName {
    /// Reads and answers, changes nothing.
    Watch,
    /// Asks before every change.
    Ask,
    /// Asks before risky changes.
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
            eprintln!("handfast: {}", terminal::clean(&error.to_string()));
            ExitCode::from(1)
        }
    }
}

fn browser(choice: BrowserChoice, data: &Path) -> Browser {
    Browser::new(BrowserSettings {
        program: choice.browser,
        profile: data.join("browser"),
        ..BrowserSettings::default()
    })
}

async fn open_browser(choice: BrowserChoice) -> Result<ExitCode, Box<dyn Error>> {
    let folders = etcetera::base_strategy::choose_native_strategy()?;
    let browser = browser(choice, &folders.data_dir().join("handfast"));
    println!("Log in to the websites that handfast may use, then close the browser.");
    let hidden = ["HANDFAST_API_KEY".into()];
    tokio::select! {
        result = browser.open_for_user(&hidden) => result?,
        result = stop_signal() => result?,
    }
    Ok(ExitCode::SUCCESS)
}

async fn do_task(run: Run) -> Result<ExitCode, Box<dyn Error>> {
    let home = etcetera::home_dir()?;
    let folders = etcetera::base_strategy::choose_native_strategy()?;
    let data = folders.data_dir().join("handfast");
    std::fs::create_dir_all(&data)?;
    let own = vec![
        data.clone(),
        folders.config_dir().join("handfast"),
        folders.cache_dir().join("handfast"),
    ];

    let key = std::env::var(&run.key_variable).ok();
    let audit = Audit::open(&data.join("audit.jsonl"), key.iter().cloned().collect())?;
    let policy = Policy::new(run.mode.into(), home.clone(), own, audit)?;
    let budget = match (run.input_price, run.output_price, run.spend) {
        (Some(input), Some(output), Some(limit)) => Some(Budget {
            input,
            cached: run.cached_price,
            output,
            limit,
        }),
        _ => None,
    };
    let provider = Provider::from_lower_str(&run.provider)
        .ok_or_else(|| format!("there is no provider called {}", run.provider))?;
    let model = Model::new(Connection {
        provider,
        url: run.url,
        key,
        model: run.model,
        images: !run.no_images,
        budget,
    })?;
    let directory = match run.directory {
        Some(directory) => directory.canonicalize()?,
        None => std::env::current_dir()?,
    };

    let browser = browser(run.browser, &data);
    let desktop = Session::new(Box::new(move || handfast_desktop::open(&data)));
    let stop = CancellationToken::new();
    let user = Terminal::new(stop.clone());
    let agent = Agent {
        model: &model,
        policy: &policy,
        user: &user,
        home,
        directory,
        steps: run.steps,
        secret_variables: vec![run.key_variable.into()],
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
        eprintln!("handfast: the browser did not end in time, so new logins may be lost.");
    }
    let code = outcome.map(|outcome| report(&outcome));
    // Also after an error, so before that is returned.
    let session = desktop.clone();
    let closing = tokio::task::spawn_blocking(move || session.close(CLOSE_TIME));
    let closed = tokio::time::timeout(CLOSE_TIME * 2, closing).await;
    if !matches!(closed, Ok(Ok(true))) {
        eprintln!("handfast: the desktop session did not close, so accessibility may still be on.");
    }
    Ok(code?)
}

/// Shows how it ended. The model's last answer is on the screen already.
fn report(outcome: &Outcome) -> ExitCode {
    let (text, code) = match outcome {
        Outcome::Done(_) => ("Done, and the model looked at the result.".into(), 0),
        Outcome::Answered(_) => ("Nothing was changed.".into(), 0),
        Outcome::Unchecked(_) => (
            "The model says it is done, but did not check the last change.".into(),
            2,
        ),
        Outcome::GaveUp(reason) => (format!("Not done. {}", terminal::clean(reason)), 1),
        Outcome::Stopped => ("Stopped.".into(), 130),
    };
    println!("\n{text}");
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
