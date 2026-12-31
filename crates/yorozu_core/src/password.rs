//! The password of a connection, and the command that prints it.

use std::{
    env,
    ffi::{OsStr, OsString},
    fmt, io,
    io::Read,
    os::unix::process::CommandExt as _,
    process::{Child, Command, ExitStatus, Stdio},
    sync::{OnceLock, mpsc},
    thread,
    time::{Duration, Instant},
};

use secrecy::SecretString;
use tokio_util::sync::CancellationToken;

use crate::Error;

const DEFAULT_SHELL: &str = "/bin/zsh";
/// Encloses the search path in the output of the login shell. The configuration
/// files of the shell can print other texts.
const MARKER: &str = "__YOROZU_PATH__";
/// The time that the configuration files of the login shell can take.
const SHELL_TIMEOUT: Duration = Duration::from_secs(5);
/// The time for the command. It can ask the user for a sign-in in a browser.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);
/// The time between two checks of a running command.
const POLL_INTERVAL: Duration = Duration::from_millis(15);
/// The time to read the rest of the output after the command ended. A helper of
/// the command can keep the output open.
const OUTPUT_TIMEOUT: Duration = Duration::from_secs(2);

/// The source of a password. The [`Debug`](fmt::Debug) output does not contain
/// the password or the command.
#[derive(Clone, Default)]
pub struct Password(Source);

#[derive(Clone, Default)]
enum Source {
    #[default]
    None,
    Text(SecretString),
    Command(SecretString),
}

impl Password {
    /// A sign-in without a password.
    pub fn none() -> Self {
        Self::default()
    }

    /// A password that the user entered or stored.
    pub fn text(password: impl Into<String>) -> Self {
        Self(Source::Text(password.into().into()))
    }

    /// A command that prints a password, such as
    /// `aws rds generate-db-auth-token …`.
    ///
    /// The shell runs the command with the search path of the login shell.
    /// Yorozu runs the command again if the server rejects the last output.
    pub fn command(command: impl Into<String>) -> Self {
        Self(Source::Command(command.into().into()))
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self.0 {
            Source::None => "Password::none()",
            Source::Text(_) => "Password::text(…)",
            Source::Command(_) => "Password::command(…)",
        })
    }
}

/// Supplies the password for each sign-in of a connection.
#[derive(Debug)]
pub(crate) struct Credentials {
    source: Password,
    /// The last output of the command.
    last: Option<SecretString>,
}

/// A password, and whether an older sign-in used it.
pub(crate) struct Supplied {
    pub password: Option<SecretString>,
    pub is_old: bool,
}

impl Credentials {
    pub fn new(source: Password) -> Self {
        Self { source, last: None }
    }

    /// Returns the password. A command runs only if it did not run before.
    pub fn get(&mut self, token: &CancellationToken) -> Result<Supplied, Error> {
        let password = match (&self.source.0, &self.last) {
            (Source::None, _) => None,
            (Source::Text(password), _) => Some(password.clone()),
            (Source::Command(_), Some(password)) => {
                return Ok(Supplied {
                    password: Some(password.clone()),
                    is_old: true,
                });
            }
            (Source::Command(command), None) => {
                let password = run(command, token)?;
                self.last = Some(password.clone());
                Some(password)
            }
        };
        Ok(Supplied {
            password,
            is_old: false,
        })
    }

    /// Forgets the output of the command, because the server rejected it.
    pub fn renew(&mut self) {
        self.last = None;
    }
}

/// Runs the command, and returns its output without the line break at the end.
fn run(command: &SecretString, token: &CancellationToken) -> Result<SecretString, Error> {
    use secrecy::ExposeSecret as _;

    let failed = |reason: &str| Error::PasswordCommand(reason.to_owned());
    let mut process = Command::new("/bin/sh");
    process.arg("-c").arg(command.expose_secret());
    if let Some(search_path) = login_search_path() {
        process.env("PATH", search_path);
    }
    let finished =
        output(process, COMMAND_TIMEOUT, token).map_err(|error| failed(&format!("{error}.")))?;
    match finished {
        Finished::Canceled => Err(Error::Canceled),
        Finished::TimedOut => Err(failed(&format!(
            "It did not end within {} seconds.",
            COMMAND_TIMEOUT.as_secs()
        ))),
        Finished::Ended(status, _) if !status.success() => {
            // The messages of the command can contain secrets.
            Err(failed(&format!("It ended with {status}.")))
        }
        Finished::Ended(_, output) => {
            let text = String::from_utf8(output).map_err(|_| failed("It printed no text."))?;
            let password = text.trim_end_matches(['\n', '\r']);
            if password.is_empty() {
                return Err(failed("It printed nothing."));
            }
            Ok(password.into())
        }
    }
}

/// Returns the search path that the login shell sets for a terminal. macOS
/// starts an app with a shorter search path.
fn login_search_path() -> Option<&'static OsStr> {
    static SEARCH_PATH: OnceLock<Option<OsString>> = OnceLock::new();
    SEARCH_PATH
        .get_or_init(|| {
            let shell = env::var_os("SHELL").unwrap_or_else(|| DEFAULT_SHELL.into());
            let search_path = read_search_path(&shell);
            if search_path.is_none() {
                log::warn!("The login shell does not report its search path");
            }
            search_path
        })
        .as_deref()
}

fn read_search_path(shell: &OsStr) -> Option<OsString> {
    let mut process = Command::new(shell);
    process
        .args(["-l", "-i", "-c"])
        // The syntax also works in fish.
        .arg(format!("printf '%s%s%s' {MARKER} \"$PATH\" {MARKER}"));
    let Finished::Ended(_, output) =
        output(process, SHELL_TIMEOUT, &CancellationToken::new()).ok()?
    else {
        return None;
    };
    let text = String::from_utf8_lossy(&output);
    let search_path = text.split(MARKER).nth(1)?;
    (!search_path.is_empty()).then(|| search_path.into())
}

enum Finished {
    Ended(ExitStatus, Vec<u8>),
    TimedOut,
    Canceled,
}

/// Runs a command, and returns its standard output.
fn output(
    mut command: Command,
    timeout: Duration,
    token: &CancellationToken,
) -> io::Result<Finished> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        // A command that takes too long must end together with its helpers.
        .process_group(0)
        .spawn()?;
    let (sender, output) = mpsc::channel();
    if let Some(mut source) = child.stdout.take() {
        thread::spawn(move || {
            let mut output = Vec::new();
            // Without a complete output, the caller waits in vain.
            if source.read_to_end(&mut output).is_ok() {
                let _ = sender.send(output);
            }
        });
    }
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(match output.recv_timeout(OUTPUT_TIMEOUT) {
                Ok(output) => Finished::Ended(status, output),
                Err(_) => Finished::TimedOut,
            });
        }
        let is_canceled = token.is_cancelled();
        if is_canceled || Instant::now() > deadline {
            end_group(&mut child)?;
            return Ok(if is_canceled {
                Finished::Canceled
            } else {
                Finished::TimedOut
            });
        }
        thread::sleep(POLL_INTERVAL);
    }
}

/// Ends a process and the helpers that it started.
fn end_group(child: &mut Child) -> io::Result<()> {
    // The standard library ends only the process itself.
    Command::new("/bin/kill")
        .args(["-TERM", "--", &format!("-{}", child.id())])
        .stderr(Stdio::null())
        .status()?;
    child.wait().map(drop)
}

#[cfg(test)]
mod tests {
    use secrecy::ExposeSecret as _;

    use super::*;

    fn get(credentials: &mut Credentials) -> Result<Option<String>, Error> {
        let supplied = credentials.get(&CancellationToken::new())?;
        Ok(supplied
            .password
            .map(|password| password.expose_secret().to_owned()))
    }

    #[test]
    fn the_debug_output_hides_the_password() {
        for password in [Password::text("s3cret"), Password::command("echo s3cret")] {
            let mut credentials = Credentials::new(password.clone());
            assert_eq!(get(&mut credentials).unwrap().as_deref(), Some("s3cret"));
            let texts = format!("{password:?} {credentials:?}");
            assert!(!texts.contains("s3cret"), "{texts}");
        }
    }

    #[test]
    fn an_error_hides_the_command_and_its_output() {
        for command in [
            "echo s3cret; echo s3cret >&2; exit 3",
            "echo s3cret >&2",
            "printf 's3cret\\377'",
        ] {
            let error = get(&mut Credentials::new(Password::command(command))).unwrap_err();
            let texts = format!("{error} {error:?}");
            assert!(!texts.contains("s3cret"), "{texts}");
            assert!(matches!(error, Error::PasswordCommand(_)));
        }
    }

    #[test]
    fn the_command_runs_again_only_after_a_rejection() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("count");
        let command = format!("echo x >> '{0}'; grep -c x '{0}'", file.display());
        let mut credentials = Credentials::new(Password::command(command));
        assert_eq!(get(&mut credentials).unwrap().as_deref(), Some("1"));
        assert_eq!(get(&mut credentials).unwrap().as_deref(), Some("1"));
        credentials.renew();
        assert_eq!(get(&mut credentials).unwrap().as_deref(), Some("2"));
    }

    #[test]
    fn a_canceled_command_ends() {
        let folder = tempfile::tempdir().unwrap();
        let (started, ended) = (folder.path().join("started"), folder.path().join("ended"));
        let command = format!(
            "touch '{}'; sleep 60; touch '{}'",
            started.display(),
            ended.display()
        );
        let token = CancellationToken::new();
        let cancel = {
            let token = token.clone();
            thread::spawn(move || {
                while !started.exists() {
                    thread::sleep(POLL_INTERVAL);
                }
                token.cancel();
            })
        };
        let result = Credentials::new(Password::command(command)).get(&token);
        assert_eq!(result.err(), Some(Error::Canceled));
        // The command did not reach its end.
        assert!(!ended.exists());
        cancel.join().unwrap();
    }
}
