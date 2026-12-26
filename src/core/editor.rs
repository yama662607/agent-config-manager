use anyhow::{bail, Context};
use std::path::Path;
use std::process::Command;

/// Run an external editor without a shell, preserving quoted program paths and arguments.
pub fn run_external_editor(editor: &str, file: &Path) -> anyhow::Result<()> {
    let args = editor_arguments(editor)?;
    let status = Command::new(&args[0])
        .args(&args[1..])
        .arg(file)
        .status()
        .context("Could not start the configured editor")?;
    if !status.success() {
        bail!("Editor exited unsuccessfully ({status}); no MCP recipe changes were applied");
    }
    Ok(())
}

fn editor_arguments(editor: &str) -> anyhow::Result<Vec<String>> {
    let mut args = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut escaped = false;
    let mut started = false;
    let mut chars = editor.chars().peekable();
    while let Some(ch) = chars.next() {
        if escaped {
            word.push(ch);
            escaped = false;
            started = true;
        } else if ch == '\\'
            && quote != Some('\'')
            && chars
                .peek()
                .is_some_and(|next| matches!(next, '\\' | '\'' | '"') || next.is_whitespace())
        {
            escaped = true;
            started = true;
        } else if Some(ch) == quote {
            quote = None;
        } else if quote.is_none() && matches!(ch, '\'' | '"') {
            quote = Some(ch);
            started = true;
        } else if quote.is_none() && ch.is_whitespace() {
            if started {
                args.push(std::mem::take(&mut word));
                started = false;
            }
        } else {
            word.push(ch);
            started = true;
        }
    }
    if escaped || quote.is_some() {
        bail!("Invalid editor command: unterminated quote or escape");
    }
    if started {
        args.push(word);
    }
    if args.first().is_none_or(|program| program.is_empty()) {
        bail!("Configured editor command is empty");
    }
    Ok(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_commands_keep_quoted_and_escaped_words() {
        for (command, expected) in [
            ("vim", vec!["vim"]),
            ("  code   --wait ", vec!["code", "--wait"]),
            ("'/a b/edit' \"x y\"", vec!["/a b/edit", "x y"]),
            (r"/a\ b/edit", vec!["/a b/edit"]),
            (r"C:\bin\edit.exe", vec![r"C:\bin\edit.exe"]),
            ("edit ''", vec!["edit", ""]),
        ] {
            assert_eq!(editor_arguments(command).unwrap(), expected, "{command}");
        }
        for command in ["", "  ", "''", "'open", "\"open"] {
            assert!(editor_arguments(command).is_err(), "{command:?}");
        }
    }
}
