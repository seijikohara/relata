//! Tests with real databases.
//!
//! The tests with a server need the path of a program, so they do not run by
//! default. The file `docs/development.md` explains how to run them.

mod changes;
mod compare;
mod exchange;
mod mysql;
mod postgres;
mod protection;
mod servers;
mod shared;
mod sign_in;
mod speed;
mod sql_server;
mod sqlite;
mod stores;
mod suggest;
mod tunnel;
