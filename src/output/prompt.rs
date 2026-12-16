//! Interactive terminal prompt helpers matching `astartectl/utils/cmdline.go`.

use std::io::{self, BufRead, Write};

use eyre::eyre;

/// Prompts `<prompt> [y/n]: ` on stdout and reads from stdin until `y`/`yes` or `n`/`no` is entered.
pub fn ask_for_confirmation(prompt: &str) -> io::Result<bool> {
    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let mut stdout = io::stdout();
    ask_for_confirmation_with(&mut reader, &mut stdout, prompt)
}

pub(crate) fn ask_for_confirmation_with(
    reader: &mut impl BufRead,
    writer: &mut impl Write,
    prompt: &str,
) -> io::Result<bool> {
    let mut line = String::new();
    loop {
        write!(writer, "{prompt} [y/n]: ")?;
        writer.flush()?;
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "EOF on stdin"));
        }
        match line.trim().to_ascii_lowercase().as_str() {
            "y" | "yes" => return Ok(true),
            "n" | "no" => return Ok(false),
            _ => {}
        }
    }
}

/// Prompts for a text input with an optional default value, respecting `non_interactive`.
pub fn prompt_choice(
    question: &str,
    default_value: &str,
    allow_empty: bool,
    non_interactive: bool,
) -> eyre::Result<String> {
    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let mut stdout = io::stdout();
    prompt_choice_with(
        &mut reader,
        &mut stdout,
        question,
        default_value,
        allow_empty,
        non_interactive,
    )
}

pub(crate) fn prompt_choice_with(
    reader: &mut impl BufRead,
    writer: &mut impl Write,
    question: &str,
    default_value: &str,
    allow_empty: bool,
    non_interactive: bool,
) -> eyre::Result<String> {
    if non_interactive {
        if !default_value.is_empty() {
            return Ok(default_value.to_string());
        }
        if allow_empty {
            return Ok(String::new());
        }
        return Err(eyre!(
            "{question}\nRequested non-interactive command, but a necessary parameter was not provided"
        ));
    }

    let mut line = String::new();
    loop {
        if default_value.is_empty() {
            write!(writer, "{question} ")?;
        } else {
            write!(writer, "{question} [{default_value}] ")?;
        }
        writer.flush()?;
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Err(eyre!("EOF while reading prompt response"));
        }
        let resp = line.trim();
        if resp.is_empty() && default_value.is_empty() && !allow_empty {
            continue;
        }
        if resp.is_empty() && !default_value.is_empty() {
            return Ok(default_value.to_string());
        }
        return Ok(resp.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn test_ask_for_confirmation() {
        let mut input = Cursor::new(b"maybe\nYES\n");
        let mut out = Vec::new();
        assert!(ask_for_confirmation_with(&mut input, &mut out, "Proceed?").unwrap());

        let mut input = Cursor::new(b"n\n");
        let mut out = Vec::new();
        assert!(!ask_for_confirmation_with(&mut input, &mut out, "Proceed?").unwrap());
    }

    #[test]
    fn test_prompt_choice() {
        assert_eq!(
            prompt_choice_with(
                &mut Cursor::new(b""),
                &mut Vec::new(),
                "Q?",
                "def",
                false,
                true
            )
            .unwrap(),
            "def"
        );
        assert!(
            prompt_choice_with(
                &mut Cursor::new(b""),
                &mut Vec::new(),
                "Q?",
                "",
                false,
                true
            )
            .is_err()
        );
        assert_eq!(
            prompt_choice_with(
                &mut Cursor::new(b"\ncustom\n"),
                &mut Vec::new(),
                "Q?",
                "",
                false,
                false
            )
            .unwrap(),
            "custom"
        );
    }
}
