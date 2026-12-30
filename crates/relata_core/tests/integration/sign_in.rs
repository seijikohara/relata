//! Tests with a server that wants to learn the password.

use std::{
    fs,
    io::{Read as _, Write as _},
    net::{TcpListener, TcpStream},
    thread,
};

use relata_core::{Error, Profile, Server, Target, Tls};

use crate::servers::{PASSWORD, USER, open, postgres, try_open, value, write};

/// Answers one sign-in, and returns the error and everything that the server
/// received.
fn sign_in(
    target: fn(Server) -> Target,
    answer: impl FnOnce(&mut TcpStream, &mut Vec<u8>) + Send,
) -> (Error, Vec<u8>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let profile = Profile::new(target(Server {
        host: "127.0.0.1".to_owned(),
        port: listener.local_addr().unwrap().port(),
        user: USER.to_owned(),
        database: None,
        tls: Tls::Off,
        tunnel: None,
    }));
    thread::scope(|scope| {
        let server = scope.spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut received = Vec::new();
            answer(&mut stream, &mut received);
            stream.read_to_end(&mut received).unwrap();
            received
        });
        let error = try_open(profile).map(drop).unwrap_err();
        (error, server.join().unwrap())
    })
}

/// Reads one part of the answer of Relata.
fn read_part(stream: &mut TcpStream, received: &mut Vec<u8>) {
    let mut part = [0; 1024];
    let count = stream.read(&mut part).unwrap();
    received.extend(&part[..count]);
}

fn check_refusal(error: &Error, received: &[u8]) {
    assert_eq!(*error, Error::PlainPassword);
    let password = PASSWORD.as_bytes();
    let has_password = received
        .windows(password.len())
        .any(|part| part == password);
    assert!(!received.is_empty() && !has_password);
}

#[test]
fn an_unknown_postgre_server_does_not_get_the_password() {
    let (error, received) = sign_in(Target::PostgreSql, |stream, received| {
        read_part(stream, received);
        // AuthenticationCleartextPassword.
        stream.write_all(&[b'R', 0, 0, 0, 8, 0, 0, 0, 3]).unwrap();
    });
    check_refusal(&error, &received);
}

#[test]
fn an_unknown_my_server_does_not_get_the_password() {
    let (error, received) = sign_in(Target::MySql, |stream, received| {
        let send = |stream: &mut TcpStream, number: u8, content: &[u8]| {
            let length = u8::try_from(content.len()).unwrap();
            stream.write_all(&[length, 0, 0, number]).unwrap();
            stream.write_all(content).unwrap();
        };
        // The version of the protocol, the version, and the number.
        let mut greeting = b"\x0a8.4.0\0\x01\0\0\0".to_vec();
        // The first part of the challenge, and the lower half of the features:
        // protocol 4.1, and an answer of 20 bytes.
        greeting.extend(b"abcdefgh\0\x01\x82");
        // The character set, the state, and the upper half of the features:
        // methods for the sign-in.
        greeting.extend(b"\x2d\x02\0\x08\0");
        // The length of the challenge, a gap, and the rest of the challenge.
        greeting.extend(b"\x15\0\0\0\0\0\0\0\0\0\0ijklmnopqrst\0");
        greeting.extend(b"mysql_native_password\0");
        send(stream, 0, &greeting);
        read_part(stream, received);
        // The request for another method.
        send(stream, 2, b"\xfemysql_clear_password\0\0");
    });
    check_refusal(&error, &received);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_server_gets_a_plain_password_only_with_a_valid_certificate() {
    let server = postgres();
    let connection = server.connect();
    let session = connection.main();
    write(
        session,
        &format!(
            "CREATE ROLE plain LOGIN PASSWORD '{}'",
            PASSWORD.replace('\'', "''")
        ),
    );
    let file = server.folder.path("data/pg_hba.conf");
    let rules = fs::read_to_string(&file).unwrap();
    fs::write(&file, format!("host all plain all password\n{rules}")).unwrap();
    value(session, "SELECT pg_reload_conf()");
    let profile = |tls| {
        server.with(|server| {
            server.user = "plain".to_owned();
            server.tls = tls;
        })
    };
    let ca_file = Some(server.folder.path("ca.pem"));
    let verified = open(profile(Tls::Verified { ca_file }));
    assert_eq!(
        value(verified.main(), "SELECT current_user").to_string(),
        "plain"
    );
    for tls in [Tls::Unverified, Tls::Off] {
        let result = try_open(profile(tls)).map(drop);
        assert_eq!(result, Err(Error::PlainPassword));
    }
}
