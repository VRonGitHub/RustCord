use super::{BrowserOptions, Error, Result};
use log::debug;
use std::process::{Command, Stdio};

/// Parses `line` to find tokens (including quoted strings), and invokes `op`
/// on each token
///
/// RustCord: a quote only starts or ends a quoted run inside the current
/// token; it never ends the token. Browser registry commands often put one
/// inside a flag, as in `--user-data-dir="C:\Profile\USER_DATA"`. Splitting
/// at that quote handed the profile path to Chromium as its own argument,
/// which it opened as a `file:///` tab (issue #820).
pub(crate) fn for_each_token<F>(line: &str, mut op: F)
where
    F: FnMut(&str),
{
    let mut token = String::new();
    let mut started = false;
    let mut in_quotes = false;
    for ch in line.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                started = true;
            }
            ' ' if !in_quotes => {
                if started {
                    op(&token);
                    token.clear();
                    started = false;
                }
            }
            _ => {
                token.push(ch);
                started = true;
            }
        }
    }
    if started {
        op(&token);
    }
}

/// Run the specified command in foreground/background
pub(crate) fn run_command(
    cmd: &mut Command,
    background: bool,
    options: &BrowserOptions,
) -> Result<()> {
    // if dry_run, we return a true, as executable existence check has
    // already been done
    if options.dry_run {
        debug!("dry-run enabled, so not running: {cmd:?}");
        return Ok(());
    }

    if background {
        debug!("background spawn: {cmd:?}");
        // if we're in background, set stdin/stdout to null and spawn a child, as we're
        // not supposed to have any interaction.
        if options.suppress_output {
            cmd.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
        } else {
            cmd
        }
        .spawn()
        .map(|_| ())
    } else {
        debug!("foreground exec: {cmd:?}");
        // if we're in foreground, use status() instead of spawn(), as we'd like to wait
        // till completion.
        // We also specifically don't suppress anything here, because we're running here
        // most likely because of a text browser
        cmd.status().and_then(|status| {
            if status.success() {
                Ok(())
            } else {
                Err(Error::other("command present but exited unsuccessfully"))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::for_each_token;

    fn tokens(line: &str) -> Vec<String> {
        let mut out = Vec::new();
        for_each_token(line, |token| out.push(token.to_string()));
        out
    }

    #[test]
    fn quoted_flag_value_stays_in_its_token() {
        assert_eq!(
            tokens(r#""C:\Program Files\Thorium\thorium.exe" --user-data-dir="C:\Users\me\Thorium\USER_DATA" -- "%1""#),
            [
                r"C:\Program Files\Thorium\thorium.exe",
                r"--user-data-dir=C:\Users\me\Thorium\USER_DATA",
                "--",
                "%1",
            ]
        );
    }

    #[test]
    fn quotes_inside_and_around_tokens_are_removed() {
        assert_eq!(tokens(r#"--profile="My Profile" "https://example.com/a b""#), [r"--profile=My Profile", "https://example.com/a b"]);
        assert_eq!(tokens(r#"browser "" --flag"#), ["browser", "", "--flag"]);
        assert_eq!(tokens("  browser   --flag  "), ["browser", "--flag"]);
    }
}

