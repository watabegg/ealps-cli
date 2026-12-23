//! Local UI only. Never accept secrets in a tool call, argv, or JSON-RPC input.
use anyhow::{Context, Result, ensure};
use std::io::{self, IsTerminal};
use std::process::Command;

pub fn prompt(gui: bool) -> Result<[String; 3]> {
    let values = if !gui && io::stdin().is_terminal() && io::stderr().is_terminal() {
        eprintln!("ealps (非公式) — ACSU 認証。本人の端末でのみ入力してください。");
        [
            rpassword::prompt_password("ACSU ID (非表示): ")?,
            rpassword::prompt_password("Password: ")?,
            rpassword::prompt_password("WisePoint (画像パスワードの英字列): ")?,
        ]
    } else {
        let result = dialog().output().context("local_dialog_unavailable")?;
        ensure!(result.status.success(), "login_cancelled");
        let input = String::from_utf8(result.stdout).context("dialog_encoding")?;
        parse(&input)?
    };
    ensure!(
        values.iter().all(|v| !v.trim().is_empty()),
        "missing_login_input"
    );
    Ok(values)
}

fn parse(input: &str) -> Result<[String; 3]> {
    let mut lines = input.lines();
    let fields = [
        lines.next().context("login_cancelled")?.to_owned(),
        lines.next().context("login_cancelled")?.to_owned(),
        lines.next().context("login_cancelled")?.to_owned(),
    ];
    ensure!(lines.next().is_none(), "unexpected_dialog_output");
    Ok(fields)
}

#[cfg(not(any(target_os = "macos", windows)))]
fn dialog() -> Command {
    let mut cmd = Command::new("/usr/bin/zenity");
    cmd.args([
        "--forms",
        "--title=ealps (非公式)",
        "--text=信州大学 ACSU にログインします。入力内容はチャットに送信されません。",
        "--add-entry=ACSU ID",
        "--add-password=パスワード",
        "--add-password=WisePoint 画像パスワード (英字列)",
        "--separator=\n",
        "--ok-label=ログイン",
    ]);
    cmd
}

#[cfg(target_os = "macos")]
fn dialog() -> Command {
    let mut cmd = Command::new("/usr/bin/osascript");
    cmd.args(["-e",r#"set resultText to {}
repeat with promptText in {"ACSU ID", "Password", "WisePoint (image password letters)"}
  set end of resultText to text returned of (display dialog (promptText as text) default answer "" with hidden answer with title "ealps (unofficial) - ACSU login")
end repeat
set AppleScript's text item delimiters to linefeed
return resultText as text"#]);
    cmd
}

#[cfg(windows)]
fn dialog() -> Command {
    let mut cmd = Command::new(
        std::path::PathBuf::from(
            std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()),
        )
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
    );
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-STA",
        "-Command",
        include_str!("dialog.ps1"),
    ]);
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dialog_requires_three_lines() {
        assert_eq!(
            parse("abc\r\nx | y\r\nABC\r\n").unwrap(),
            ["abc", "x | y", "ABC"]
        );
        assert!(parse("abc\nx").is_err());
        assert!(parse("abc\nx\ny\nz").is_err());
    }
}
