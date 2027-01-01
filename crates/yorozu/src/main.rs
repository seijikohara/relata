//! Starts the app.

use env_logger::{Builder, Logger};
use log::{Log, Metadata, Record};

/// The part of the driver for Cassandra that writes the complete text of every statement at
/// the level `trace`. A statement can contain a password, for example `CREATE ROLE mina WITH
/// PASSWORD = '…'`.
const STATEMENTS: &str = "scylla::observability";

/// Writes the log without the statements. A filter of `env_logger` is not sufficient, because
/// a more specific filter in `RUST_LOG` has priority over it.
struct WithoutStatements(Logger);

impl Log for WithoutStatements {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        !metadata.target().starts_with(STATEMENTS) && self.0.enabled(metadata)
    }

    fn log(&self, record: &Record<'_>) {
        if self.enabled(record.metadata()) {
            self.0.log(record);
        }
    }

    fn flush(&self) {
        self.0.flush();
    }
}

fn main() {
    let logger = WithoutStatements(Builder::from_default_env().build());
    log::set_max_level(logger.0.filter());
    log::set_boxed_logger(Box::new(logger)).expect("the app has no other logger");
    yorozu::run();
}

#[cfg(test)]
mod tests {
    use std::{
        io::{self, Write},
        sync::{Arc, Mutex},
    };

    use env_logger::Target;

    use super::*;

    #[derive(Clone, Default)]
    struct Output(Arc<Mutex<Vec<u8>>>);

    impl Write for Output {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn no_filter_writes_the_statements_of_cassandra() {
        for filters in ["trace", "scylla::observability::driver_tracing=trace,trace"] {
            let output = Output::default();
            let logger = Builder::new()
                .parse_filters(filters)
                .target(Target::Pipe(Box::new(output.clone())))
                .build();
            let logger = WithoutStatements(logger);
            for (target, text) in [
                ("scylla::observability::driver_tracing", "hunter2"),
                ("scylla::network::connection", "connected"),
            ] {
                let metadata = Metadata::builder()
                    .level(log::Level::Trace)
                    .target(target)
                    .build();
                let mut record = Record::builder();
                record.metadata(metadata);
                logger.log(&record.args(format_args!("{text}")).build());
            }
            let output = String::from_utf8(output.0.lock().unwrap().clone()).unwrap();
            assert!(output.contains("connected"), "{filters}: {output}");
            assert!(!output.contains("hunter2"), "{filters}: {output}");
        }
    }
}
