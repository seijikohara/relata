//! Tests with an SSH server on this Mac. The tests create their own keys, and
//! they do not read `~/.ssh`.

use std::{
    env, fs,
    io::{BufRead as _, BufReader},
    path::Path,
    process::{Child, Command, Stdio},
    sync::Arc,
    thread,
    time::Duration,
};

use yorozu_core::{Access, Control, Error, Profile, Tls, Tunnel, Value};

use crate::servers::{
    Files, TestServer, free_port, open, postgres, supervise, try_open, try_run, value, wait_until,
};

/// The settings of a tunnel for the program that this test starts.
const HELPER_PROFILE: &str = "YOROZU_TEST_HELPER_PROFILE";
const HELPER_READY: &str = "the tunnel is open";

/// An SSH server that only forwards connections.
pub struct SshServer {
    port: u16,
    folder: Files,
    process: Child,
}

impl Drop for SshServer {
    fn drop(&mut self) {
        drop(self.process.stdin.take());
        let _ = self.process.wait();
    }
}

impl SshServer {
    pub fn start() -> Self {
        let folder = Files::new();
        for name in ["host", "client", "stranger"] {
            let status = Command::new("/usr/bin/ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-f"])
                .arg(folder.path(name))
                .status()
                .unwrap();
            assert!(status.success());
        }
        let port = free_port();
        let config = format!(
            "ListenAddress 127.0.0.1:{port}\nHostKey {}\nAuthorizedKeysFile {}\nPidFile none\n\
             StrictModes no\nUsePAM no\nPasswordAuthentication no\n\
             KbdInteractiveAuthentication no\nAllowTcpForwarding local\nPermitTTY no\n\
             PermitUserRC no\nForceCommand /usr/bin/false\n",
            folder.path("host").display(),
            folder.path("client.pub").display(),
        );
        fs::write(folder.path("sshd_config"), config).unwrap();
        let process = supervise(
            Path::new("/usr/sbin/sshd"),
            &[
                "-D",
                "-e",
                "-f",
                folder.path("sshd_config").to_str().unwrap(),
            ],
            "TERM",
            &folder.path("sshd.log"),
        );
        let address = ("127.0.0.1", port);
        wait_until(|| std::net::TcpStream::connect(address).is_ok());
        Self {
            port,
            folder,
            process,
        }
    }

    /// Returns the settings for a tunnel with the key `client` or `stranger`.
    pub fn tunnel(&self, key: &str) -> Tunnel {
        let key = self.folder.path(key);
        let arguments = [
            "-F",
            "/dev/null",
            "-i",
            key.to_str().unwrap(),
            "-p",
            &self.port.to_string(),
            "-o",
            "IdentitiesOnly=yes",
            "-o",
            "IdentityAgent=none",
            "-o",
            "StrictHostKeyChecking=no",
            "-o",
            "UserKnownHostsFile=/dev/null",
        ];
        Tunnel {
            destination: "127.0.0.1".to_owned(),
            arguments: arguments.map(str::to_owned).to_vec(),
        }
    }

    /// Returns a profile that uses this server.
    fn profile(&self, server: &TestServer) -> Profile {
        server.with(|server| server.tunnel = Some(self.tunnel("client")))
    }

    /// Returns the processes of the tunnels through this server.
    pub fn tunnels(&self) -> Vec<u32> {
        let output = Command::new("/bin/ps")
            .args(["-axww", "-o", "pid=,command="])
            .output()
            .unwrap();
        let key = self.folder.path("client");
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter(|line| line.contains(&format!("-i {}", key.display())))
            .filter_map(|line| line.split_whitespace().next()?.parse().ok())
            .collect()
    }
}

fn servers() -> (Arc<TestServer>, SshServer) {
    (postgres(), SshServer::start())
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_tunnel_ends_with_its_connection() {
    let (server, ssh) = servers();
    let mut profile = ssh.profile(&server);
    let ca_file = Some(server.folder.path("ca.pem"));
    if let yorozu_core::Target::PostgreSql(server) = &mut profile.target {
        // The certificate contains the name of the database server.
        server.tls = Tls::Verified { ca_file };
    }
    let connection = open(profile);
    let session = connection.open_session(&Control::default()).unwrap();
    assert_eq!(value(&session, "SELECT 1"), Value::Integer(1));
    // The sessions share one tunnel. It consists of `ssh` and two shells.
    let tunnels = ssh.tunnels();
    assert_eq!(tunnels.len(), 3, "{tunnels:?}");
    // A cancellation also uses the tunnel.
    let control = Control::default();
    thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(200));
            control.cancel();
        });
        let statement = yorozu_core::Statement::read(server.sql.sleep);
        let result = session.run(&statement, 10, &control, &mut |_| {});
        assert_eq!(result.map(drop), Err(Error::Canceled));
    });
    assert!(connection.close());
    assert_eq!(ssh.tunnels(), [0_u32; 0]);

    let connection = open(ssh.profile(&server));
    drop(connection);
    wait_until(|| ssh.tunnels().is_empty());
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_lost_tunnel_starts_again() {
    let (server, ssh) = servers();
    let connection = open(ssh.profile(&server));
    let session = connection.main();
    let kill = || {
        for process in ssh.tunnels() {
            let _ = Command::new("/bin/kill").arg(process.to_string()).status();
        }
        wait_until(|| ssh.tunnels().is_empty());
    };
    kill();
    // The statement of a user fails once, but a read of the app connects again.
    assert!(session.schemas(&Control::default()).is_ok());
    assert_eq!(ssh.tunnels().len(), 3);
    // The other sessions use the new tunnel too.
    let other = connection.open_session(&Control::default()).unwrap();
    assert_eq!(ssh.tunnels().len(), 3);
    kill();
    for session in [session, &other] {
        assert!(session.schemas(&Control::default()).is_ok());
        let result = try_run(session, Access::Read, "SELECT 1");
        assert_eq!(result, Err(Error::SettingsLost));
        assert_eq!(value(session, "SELECT 1"), Value::Integer(1));
    }
    assert_eq!(ssh.tunnels().len(), 3);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_failure_shows_the_reason_of_ssh() {
    let (server, ssh) = servers();
    let stranger = server.with(|server| server.tunnel = Some(ssh.tunnel("stranger")));
    let Err(Error::Tunnel(reason)) = try_open(stranger) else {
        panic!("the SSH server accepted another key");
    };
    assert!(reason.contains("Permission denied (publickey)"), "{reason}");
    // The SSH server cannot reach the database.
    let port = free_port();
    let unreachable = server.with(|server| {
        server.tunnel = Some(ssh.tunnel("client"));
        server.port = port;
    });
    let Err(Error::Connect { address, reason }) = try_open(unreachable) else {
        panic!("nothing listens at the port");
    };
    assert_eq!(address, format!("localhost:{port}"));
    assert!(reason.contains("Connection refused"), "{reason}");
    wait_until(|| ssh.tunnels().is_empty());
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn no_tunnel_outlives_a_crash() {
    let (server, ssh) = servers();
    let profile = serde_json::to_string(&ssh.profile(&server)).unwrap();
    let mut helper = Command::new(env::current_exe().unwrap())
        .args([
            "tunnel::keeps_a_tunnel_open",
            "--exact",
            "--ignored",
            "--nocapture",
        ])
        .env(HELPER_PROFILE, profile)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let is_ready = BufReader::new(helper.stdout.take().unwrap())
        .lines()
        .map_while(Result::ok)
        .any(|line| line.contains(HELPER_READY));
    assert!(is_ready);
    assert_eq!(ssh.tunnels().len(), 3);
    // The signal KILL gives the program no chance to end the tunnel.
    helper.kill().unwrap();
    helper.wait().unwrap();
    wait_until(|| ssh.tunnels().is_empty());
}

/// The program that [`no_tunnel_outlives_a_crash`] starts.
#[test]
#[ignore = "another test starts this program"]
fn keeps_a_tunnel_open() {
    let Ok(profile) = env::var(HELPER_PROFILE) else {
        return;
    };
    let connection = open(serde_json::from_str(&profile).unwrap());
    let result = try_run(connection.main(), Access::Read, "SELECT 1");
    assert!(result.is_ok());
    println!("{HELPER_READY}");
    thread::sleep(Duration::from_secs(60));
}
