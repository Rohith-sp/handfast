//! Shows a task in the terminal and asks for approvals there.

use crossterm::{
    event::{self, Event as Input, KeyCode, KeyEventKind, KeyModifiers},
    terminal,
};
use handfast_agent::{Event, User, Verdict};
use handfast_policy::Request;
use std::{
    io::{self, IsTerminal, Write},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

/// Keys are ignored for this long after a question appears, because the user
/// may be in the middle of typing something else.
const IGNORED: Duration = Duration::from_millis(500);
const POLL: Duration = Duration::from_millis(50);
/// How much of an output is shown.
const SHOWN_LINES: usize = 12;

pub struct Terminal {
    stop: CancellationToken,
}

impl Terminal {
    pub fn new(stop: CancellationToken) -> Self {
        Self { stop }
    }

    /// Asks a question. Only a key press in a real terminal can say yes.
    async fn ask(&self, question: String) -> bool {
        if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
            println!("{question}\nNo: there is no terminal to ask in.");
            return false;
        }
        // Dropping this future ends the waiting below.
        let ended = CancellationToken::new();
        let _guard = ended.clone().drop_guard();
        let stop = self.stop.clone();
        let answer = tokio::task::spawn_blocking(move || {
            print!("{question}\n[y] yes  [n] no  ");
            io::stdout().flush()?;
            let answer = wait_for_key(&stop, &ended);
            println!(
                "{}",
                if matches!(answer, Ok(true)) {
                    "yes"
                } else {
                    "no"
                }
            );
            answer
        });
        matches!(answer.await, Ok(Ok(true)))
    }
}

/// Restores the terminal however the question ends.
struct RawMode;

impl RawMode {
    fn start() -> io::Result<Self> {
        terminal::enable_raw_mode()?;
        Ok(Self)
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
    }
}

fn wait_for_key(stop: &CancellationToken, ended: &CancellationToken) -> io::Result<bool> {
    let _raw = RawMode::start()?;
    let asked = Instant::now();
    while !stop.is_cancelled() && !ended.is_cancelled() {
        if !event::poll(POLL)? {
            continue;
        }
        let Input::Key(key) = event::read()? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        // In this mode, the terminal does not turn Ctrl-C into a signal.
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            if key.code == KeyCode::Char('c') {
                stop.cancel();
            }
            continue;
        }
        if asked.elapsed() < IGNORED {
            continue;
        }
        match key.code {
            KeyCode::Char('y' | 'Y') => return Ok(true),
            KeyCode::Char('n' | 'N') | KeyCode::Esc => return Ok(false),
            _ => {}
        }
    }
    Ok(false)
}

impl User for Terminal {
    async fn approve(&self, request: &Request, content: Option<&str>) -> bool {
        let mut question = format!(
            "\nMay handfast {}?",
            clean_line(&request.action().to_string())
        );
        for risk in request.risks() {
            question.push_str(&format!("\n  Careful: {risk}."));
        }
        if let Some(content) = content {
            question.push('\n');
            question.push_str(&indent(content, usize::MAX));
        }
        self.ask(question).await
    }

    async fn go_on(&self, reason: &str) -> bool {
        self.ask(format!("\n{} Go on?", clean_line(reason))).await
    }

    fn event(&self, event: Event<'_>) {
        match event {
            Event::Answered { took, tokens, cost } => {
                let tokens = tokens.map_or(String::new(), |tokens| {
                    format!(
                        ", {} tokens in ({} from the cache), {} out",
                        tokens.input, tokens.cached, tokens.output
                    )
                });
                let cost = cost.map_or(String::new(), |cost| format!(", about {cost:.4} so far"));
                println!("\n[model: {:.1} s{tokens}{cost}]", took.as_secs_f64());
            }
            Event::Shortened => println!("[the conversation was shortened]"),
            Event::Checked(verdict) => match verdict {
                Verdict::Confirmed => println!("[the checker confirms it]"),
                Verdict::Gap(gap) => {
                    println!("[the checker found a gap:]\n{}", indent(gap, SHOWN_LINES));
                }
                Verdict::Failed(error) => {
                    println!("[the checker failed: {}]", clean_line(error));
                }
            },
            Event::Said(text) => println!("{}", indent(text, usize::MAX)),
            Event::Doing(action) => println!("> {}", clean_line(&action.to_string())),
            Event::Finished {
                worked,
                output,
                took,
            } => {
                if !output.is_empty() {
                    println!("{}", indent(output, SHOWN_LINES));
                }
                let result = if worked { "worked" } else { "failed" };
                println!("[{result}: {:.1} s]", took.as_secs_f64());
            }
        }
    }
}

/// Marks every line, so that no text can look like a question from handfast.
fn indent(text: &str, most: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut shown: Vec<String> = lines
        .iter()
        .take(most)
        .map(|line| format!("  | {}", clean_line(line)))
        .collect();
    if lines.len() > most {
        shown.push(format!("  | [{} more lines]", lines.len() - most));
    }
    shown.join("\n")
}

/// Makes characters visible that could move the cursor, hide text or change
/// its order. Keeps line breaks.
pub fn clean(text: &str) -> String {
    let lines: Vec<String> = text.split('\n').map(clean_line).collect();
    lines.join("\n")
}

fn clean_line(text: &str) -> String {
    let mut cleaned = String::with_capacity(text.len());
    for c in text.chars() {
        let hidden = matches!(c,
            '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
            | '\u{e0000}'..='\u{e007f}');
        if (c.is_control() && c != '\t') || hidden {
            cleaned.extend(c.escape_default());
        } else {
            cleaned.push(c);
        }
    }
    cleaned
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tricks_become_visible() {
        assert_eq!(clean_line("rm x\r\u{1b}[2Kls"), "rm x\\r\\u{1b}[2Kls");
        assert_eq!(clean_line("a\u{202e}b\nc"), "a\\u{202e}b\\nc");
        assert_eq!(clean("a\nb é 日本"), "a\nb é 日本");
        assert_eq!(indent("a\nb\nc", 2), "  | a\n  | b\n  | [1 more lines]");
    }
}
