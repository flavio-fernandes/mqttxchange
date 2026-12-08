//! The `simulate --input` file: one message per line,
//! `[@TIME|+DELTA] [from=BROKER] TOPIC [PAYLOAD] [qos=0|1|2] [retain]`.
//!
//! `@TIME` is virtual time since the start, `+DELTA` is after the previous line,
//! and a line with neither happens at the same instant as the previous one. Times
//! never go backwards. A payload containing whitespace, or one that reads like an
//! option, is written in double quotes with `\\`, `\"`, `\n`, `\r` and `\t`
//! escapes; `""` is an empty payload. `#` at the start of a token begins a comment.
use crate::{
    config::duration::Window,
    mqtt::transport::{Message, Qos},
};
use std::time::Duration;

/// One message from the input file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputMessage {
    /// 1-based line number in the input file.
    pub line: usize,
    /// Virtual time since the start of the simulation.
    pub at: Duration,
    /// Only sessions of this broker receive it; every subscribed broker otherwise.
    pub from: Option<String>,
    /// The publish as a source broker would deliver it.
    pub message: Message,
}

/// A malformed input line, by position; the line's text is not echoed.
#[derive(Debug, thiserror::Error)]
#[error("{file}:{line}: {problem}")]
pub struct InputError {
    /// Input file as given on the command line.
    pub file: String,
    /// 1-based line number.
    pub line: usize,
    /// What was expected.
    pub problem: &'static str,
}

struct Token {
    text: String,
    quoted: bool,
}

const OPTION_HINT: &str =
    "expected qos=0|1|2 or retain after the payload; quote a payload containing spaces";

/// Parse a whole input file; `file` names it in diagnostics.
///
/// # Errors
/// The first malformed line, with its number and what was expected.
pub fn parse(text: &str, file: &str) -> Result<Vec<InputMessage>, InputError> {
    let mut messages = Vec::new();
    let mut clock = Duration::ZERO;
    for (index, raw) in text.lines().enumerate() {
        let fail = |problem| InputError {
            file: file.to_owned(),
            line: index + 1,
            problem,
        };
        let tokens = tokenize(raw).map_err(fail)?;
        if tokens.is_empty() {
            continue;
        }
        let parsed = parse_line(tokens, clock).map_err(fail)?;
        clock = parsed.0;
        messages.push(InputMessage {
            line: index + 1,
            at: parsed.0,
            from: parsed.1,
            message: parsed.2,
        });
    }
    Ok(messages)
}

fn parse_line(
    tokens: Vec<Token>,
    clock: Duration,
) -> Result<(Duration, Option<String>, Message), &'static str> {
    let mut tokens = tokens.into_iter().peekable();
    let mut at = clock;
    if let Some(time) =
        tokens.next_if(|t| !t.quoted && (t.text.starts_with('@') || t.text.starts_with('+')))
    {
        const TIME: &str = "expected a time such as @0, @250ms, @1.5s or +100ms";
        let (kind, value) = time.text.split_at(1);
        let offset = if value == "0" {
            Duration::ZERO
        } else {
            value.parse::<Window>().map_err(|_| TIME)?.0
        };
        at = if kind == "@" {
            offset
        } else {
            clock.checked_add(offset).ok_or(TIME)?
        };
        if at < clock {
            return Err("time goes backwards; expected lines in time order");
        }
    }
    let from = match tokens.next_if(|t| !t.quoted && t.text.starts_with("from=")) {
        Some(token) if token.text.len() > "from=".len() => Some(token.text[5..].to_owned()),
        Some(_) => return Err("from=: expected a broker name"),
        None => None,
    };
    let topic = tokens.next().ok_or("expected a topic")?.text;
    if !super::concrete_topic(&topic) {
        return Err("expected a concrete, non-empty topic without + or # wildcards");
    }
    let payload = tokens
        .next_if(|t| t.quoted || !is_option(&t.text))
        .map(|t| t.text)
        .unwrap_or_default();
    let (mut qos, mut retain) = (Qos::AtMostOnce, false);
    for token in tokens {
        match (token.quoted, token.text.as_str()) {
            (false, "retain") => retain = true,
            (false, "qos=0") => qos = Qos::AtMostOnce,
            (false, "qos=1") => qos = Qos::AtLeastOnce,
            (false, "qos=2") => qos = Qos::ExactlyOnce,
            _ => return Err(OPTION_HINT),
        }
    }
    let message = Message {
        topic,
        payload: payload.into_bytes(),
        qos,
        retain,
    };
    Ok((at, from, message))
}

fn is_option(text: &str) -> bool {
    text == "retain" || text.starts_with("qos=")
}

fn tokenize(raw: &str) -> Result<Vec<Token>, &'static str> {
    let mut tokens = Vec::new();
    let mut chars = raw.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        match chars.peek() {
            None | Some('#') => return Ok(tokens),
            Some('"') => {
                chars.next();
                let mut text = String::new();
                loop {
                    match chars.next() {
                        None => return Err("unterminated quoted payload; expected a closing \""),
                        Some('"') => break,
                        Some('\\') => text.push(match chars.next() {
                            Some('n') => '\n',
                            Some('r') => '\r',
                            Some('t') => '\t',
                            Some(c @ ('\\' | '"')) => c,
                            _ => {
                                return Err("unknown escape; expected \\\\, \\\", \\n, \\r or \\t");
                            }
                        }),
                        Some(c) => text.push(c),
                    }
                }
                if chars.peek().is_some_and(|c| !c.is_whitespace()) {
                    return Err("expected whitespace after a closing quote");
                }
                tokens.push(Token { text, quoted: true });
            }
            Some(_) => {
                let mut text = String::new();
                while let Some(c) = chars.next_if(|c| !c.is_whitespace()) {
                    text.push(c);
                }
                tokens.push(Token {
                    text,
                    quoted: false,
                });
            }
        }
    }
}
