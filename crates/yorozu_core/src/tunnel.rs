//! The SSH tunnel between this Mac and a server.

use std::{
    io::{self, BufRead as _, BufReader},
    net::{Ipv4Addr, TcpListener},
    os::unix::process::CommandExt as _,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use tokio_util::sync::CancellationToken;

use crate::{Error, Server, Tunnel};

const SSH: &str = "/usr/bin/ssh";
/// `ssh` runs a local command after it opened the port. The command prints this
/// text.
const READY: &str = "yorozu-tunnel-ready";
/// The number of ports to try. Another program can take a free port before
/// `ssh` opens it.
const PORT_ATTEMPTS: usize = 3;
/// The part of the message of `ssh` about a port that is not free.
const PORT_IN_USE: &str = "Address already in use";
/// The time between two checks of a starting tunnel.
const POLL_INTERVAL: Duration = Duration::from_millis(10);
/// The time that `ssh` can take to end.
const END_TIMEOUT: Duration = Duration::from_secs(2);
/// The number of lines of `ssh` that this crate keeps for an explanation.
const KEPT_LINES: usize = 20;

/// Runs `ssh`, and ends it as soon as the standard input closes. The standard
/// input also closes if the app crashes, so `ssh` never outlives the app.
const SUPERVISOR: &str = r#"
exec 3<&0
"$@" </dev/null 3<&- &
ssh=$!
{ read -r _ <&3; kill "$ssh"; } >/dev/null 2>&1 &
watch=$!
exec 3<&-
wait "$ssh"
status=$?
kill "$watch" 2>/dev/null
exit "$status"
"#;

/// What the local port of a tunnel leads to.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Forward<'a> {
    /// The server.
    Server(&'a Server),
    /// Every address that the SSH server can reach. The port is a SOCKS5 proxy, for a
    /// group of servers with more than one address.
    Any,
}

/// A running tunnel. It ends together with this value.
#[derive(Debug)]
pub(crate) struct RunningTunnel {
    process: Child,
    /// Keeps `ssh` alive. See [`SUPERVISOR`].
    input: Option<ChildStdin>,
    /// The local port, see [`Forward`].
    port: u16,
    messages: Messages,
}

impl RunningTunnel {
    /// Starts `ssh`, and waits until the local port is open.
    pub fn start(
        tunnel: &Tunnel,
        forward: Forward<'_>,
        timeout: Duration,
        token: &CancellationToken,
    ) -> Result<Self, Error> {
        let mut attempts = 1;
        loop {
            let port = free_port().map_err(|error| Error::Tunnel(error.to_string()))?;
            match Self::start_at(port, tunnel, forward, timeout, token) {
                Err(Error::Tunnel(message))
                    if message.contains(PORT_IN_USE) && attempts < PORT_ATTEMPTS =>
                {
                    attempts += 1;
                }
                result => return result,
            }
        }
    }

    fn start_at(
        port: u16,
        tunnel: &Tunnel,
        forward: Forward<'_>,
        timeout: Duration,
        token: &CancellationToken,
    ) -> Result<Self, Error> {
        log::info!("Starting an SSH tunnel to {}", tunnel.destination);
        let mut process = Command::new("/bin/sh")
            .args(["-c", SUPERVISOR, "yorozu-tunnel", SSH])
            .args(arguments(port, tunnel, forward, timeout))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // The app ends the tunnel, not the terminal that started the app.
            .process_group(0)
            .spawn()
            .map_err(|error| Error::Tunnel(error.to_string()))?;
        let is_ready = Arc::new(AtomicBool::new(false));
        if let Some(output) = process.stdout.take() {
            let is_ready = is_ready.clone();
            read_lines(output, move |line| {
                if line == READY {
                    is_ready.store(true, Ordering::Release);
                }
            });
        }
        let messages = Messages::default();
        if let Some(errors) = process.stderr.take() {
            let messages = messages.clone();
            read_lines(errors, move |line| messages.push(line));
        }
        let mut running = Self {
            input: process.stdin.take(),
            process,
            port,
            messages,
        };
        let deadline = Instant::now() + timeout;
        loop {
            if is_ready.load(Ordering::Acquire) {
                return Ok(running);
            }
            if !running.is_alive() {
                // The thread that reads the messages can be a little late.
                thread::sleep(POLL_INTERVAL);
                return Err(Error::Tunnel(running.explain("ssh ended.")));
            }
            if token.is_cancelled() {
                return Err(Error::Canceled);
            }
            if Instant::now() > deadline {
                let reason = format!("ssh did not connect within {} seconds.", timeout.as_secs());
                return Err(Error::Tunnel(running.explain(&reason)));
            }
            thread::sleep(POLL_INTERVAL);
        }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Returns whether `ssh` still runs.
    pub fn is_alive(&mut self) -> bool {
        matches!(self.process.try_wait(), Ok(None))
    }

    /// Returns the last messages of `ssh`, or `otherwise` if there are none.
    pub fn explain(&self, otherwise: &str) -> String {
        let messages = self.messages.text();
        if messages.is_empty() {
            otherwise.to_owned()
        } else {
            messages
        }
    }
}

impl Drop for RunningTunnel {
    fn drop(&mut self) {
        // The supervisor ends `ssh` as soon as its standard input closes.
        self.input = None;
        let deadline = Instant::now() + END_TIMEOUT;
        while self.is_alive() {
            if Instant::now() > deadline {
                log::warn!("The SSH tunnel does not end");
                let _ = self.process.kill();
                let _ = self.process.wait();
                return;
            }
            thread::sleep(POLL_INTERVAL);
        }
    }
}

/// The last messages of `ssh`.
#[derive(Clone, Debug, Default)]
struct Messages(Arc<Mutex<Vec<String>>>);

impl Messages {
    fn push(&self, line: &str) {
        let mut lines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if lines.len() == KEPT_LINES {
            lines.remove(0);
        }
        lines.push(line.to_owned());
    }

    fn text(&self) -> String {
        let lines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        lines.join("\n")
    }
}

fn read_lines(
    source: impl io::Read + Send + 'static,
    mut on_line: impl FnMut(&str) + Send + 'static,
) {
    thread::spawn(move || {
        for line in BufReader::new(source).lines().map_while(Result::ok) {
            on_line(line.trim_end());
        }
    });
}

fn free_port() -> io::Result<u16> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    Ok(listener.local_addr()?.port())
}

/// Returns the arguments of `ssh`. The first value of an option wins, so the
/// configuration of the user cannot change these options.
fn arguments(port: u16, tunnel: &Tunnel, forward: Forward<'_>, timeout: Duration) -> Vec<String> {
    let forward = match forward {
        Forward::Server(server) => {
            let host = if server.host.contains(':') {
                format!("[{}]", server.host)
            } else {
                server.host.clone()
            };
            [
                "-L".to_owned(),
                format!("127.0.0.1:{port}:{host}:{}", server.port),
            ]
        }
        Forward::Any => ["-D".to_owned(), format!("127.0.0.1:{port}")],
    };
    let options = [
        // The app has no terminal for a question.
        "BatchMode=yes".to_owned(),
        "ExitOnForwardFailure=yes".to_owned(),
        // A shared connection would keep the port open after `ssh` ended.
        "ControlMaster=no".to_owned(),
        "ControlPath=none".to_owned(),
        format!("ConnectTimeout={}", timeout.as_secs().max(1)),
        // The tunnel ends if the network does not answer for 45 seconds.
        "ServerAliveInterval=15".to_owned(),
        "ServerAliveCountMax=3".to_owned(),
        "PermitLocalCommand=yes".to_owned(),
        format!("LocalCommand=echo {READY}"),
    ];
    let mut arguments = vec!["-N".to_owned(), "-T".to_owned()];
    for option in options {
        arguments.extend(["-o".to_owned(), option]);
    }
    arguments.extend(forward);
    arguments.extend(tunnel.arguments.iter().cloned());
    // A destination that starts with a hyphen is not an option.
    arguments.extend(["--".to_owned(), tunnel.destination.clone()]);
    arguments
}

#[cfg(test)]
mod tests {
    use crate::Tls;

    use super::*;

    /// The status of a shell for a process that the signal `TERM` ended.
    const ENDED_BY_SIGNAL: i32 = 128 + 15;

    fn server(host: &str) -> Server {
        Server {
            host: host.to_owned(),
            port: 5432,
            user: "app".to_owned(),
            database: None,
            tls: Tls::Off,
            tunnel: None,
        }
    }

    #[test]
    fn the_destination_is_never_an_option() {
        let tunnel = Tunnel {
            destination: "-oProxyCommand=touch /tmp/x".to_owned(),
            arguments: vec!["-p".to_owned(), "2222".to_owned()],
        };
        let server = server("::1");
        let timeout = Duration::from_secs(5);
        let any = arguments(4000, &tunnel, Forward::Any, timeout);
        assert_eq!(any[any.len() - 6..][..2], ["-D", "127.0.0.1:4000"]);
        let arguments = arguments(4000, &tunnel, Forward::Server(&server), timeout);
        let end = &arguments[arguments.len() - 6..];
        assert_eq!(
            end,
            [
                "-L",
                "127.0.0.1:4000:[::1]:5432",
                "-p",
                "2222",
                "--",
                "-oProxyCommand=touch /tmp/x"
            ]
        );
    }

    #[test]
    fn a_failure_contains_the_reason_of_ssh() {
        let tunnel = Tunnel {
            destination: "localhost".to_owned(),
            // Nothing listens at the port 1.
            arguments: ["-F", "/dev/null", "-p", "1"].map(str::to_owned).to_vec(),
        };
        let result = RunningTunnel::start(
            &tunnel,
            Forward::Server(&server("localhost")),
            Duration::from_secs(10),
            &CancellationToken::new(),
        );
        let Err(Error::Tunnel(message)) = result else {
            panic!("{result:?}");
        };
        assert!(message.contains("Connection refused"), "{message}");
    }

    #[test]
    fn the_supervisor_ends_its_process_with_the_input() {
        let mut supervisor = Command::new("/bin/sh")
            .args(["-c", SUPERVISOR, "yorozu-tunnel", "/bin/sleep", "60"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        thread::sleep(Duration::from_millis(100));
        assert!(supervisor.try_wait().unwrap().is_none());
        drop(supervisor.stdin.take());
        // A process that ends by itself has the status 0.
        assert_eq!(supervisor.wait().unwrap().code(), Some(ENDED_BY_SIGNAL));
    }

    #[test]
    fn the_supervisor_returns_the_status() {
        let mut supervisor = Command::new("/bin/sh")
            .args(["-c", SUPERVISOR, "yorozu-tunnel", "/bin/sh", "-c", "exit 7"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        // The function `wait` would close the standard input.
        let status = loop {
            if let Some(status) = supervisor.try_wait().unwrap() {
                break status;
            }
            thread::sleep(POLL_INTERVAL);
        };
        assert_eq!(status.code(), Some(7));
    }
}
