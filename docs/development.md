# Development

## Checks

The CI runs these commands. Run them before each commit.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
```

`cargo test` runs the unit tests and the tests with SQLite. They need no server.

## Tests with a server

The tests in `crates/yorozu_core/tests/integration` also use real servers. These tests do not run by
default, because they need programs that this repository does not contain.

| Variable | Value | Tests |
| --- | --- | --- |
| `YOROZU_TEST_MYSQLD` | The path of `mysqld` or `mariadbd` | `mysql::` |
| `YOROZU_TEST_POSTGRES` | The path of `postgres`. `initdb` must be in the same folder. | `postgres::`, `tunnel::`, `sign_in::` |
| `YOROZU_TEST_MONGOD` | The path of `mongod` | `stores::mongo::` |
| `YOROZU_TEST_SQL_SERVER_HOST`, `_PORT`, `_USER`, `_PASSWORD` | A running SQL Server | `sql_server::` |
| `YOROZU_TEST_REDIS` | The path of `redis-server` with TLS | `stores::redis::` |
| `YOROZU_TEST_REDIS_MODULES` | The folder with `rejson.so`, `redisearch.so`, `redistimeseries.so`, and `redisbloom.so` for the same version | `stores::redis::` |
| `YOROZU_TEST_VALKEY` | The path of `valkey-server` with TLS | `stores::redis::` |
| `YOROZU_TEST_NEO4J` | The folder of Neo4j with `bin/neo4j`. The server needs Java 21 or later. | `stores::neo4j::` |
| `YOROZU_TEST_OPENSEARCH` | The folder of OpenSearch with `bin/opensearch` and its own Java in `jdk`. The plugin `opensearch-security` must be present. | `stores::search::` |

```sh
YOROZU_TEST_POSTGRES="$servers/postgres/bin/postgres" \
  cargo test -p yorozu_core --test integration postgres:: -- --ignored
```

The tests `protection::` try to change data through a protected connection. The test
`protection::of_my_server_stops_hidden_changes` needs MySQL, and
`protection::of_postgre_server_stops_hidden_changes` needs PostgreSQL.

The tests start their own servers, except SQL Server. Each server listens on a free port of
127.0.0.1, keeps its data in a temporary folder, and ends together with the tests.

The tests of the SSH tunnel start `/usr/sbin/sshd` with temporary keys. They do not read `~/.ssh`,
and Remote Login can stay off.

### Get the servers

Put the servers in a temporary folder. The tests do not need an installation.

```sh
servers=$(mktemp -d)
```

#### PostgreSQL

Maven Central has PostgreSQL for a Mac with Apple silicon. Each file has a checksum.

```sh
version=19.0.0 # The oldest supported version is 12.10.0.
name=embedded-postgres-binaries-darwin-arm64v8
url=https://repo1.maven.org/maven2/io/zonky/test/postgres/$name/$version/$name-$version.jar
curl -fL "$url" -o "$servers/postgres.jar"
echo "$(curl -fsL "$url.sha1")  $servers/postgres.jar" | shasum -c
mkdir "$servers/postgres"
unzip -q "$servers/postgres.jar" -d "$servers/postgres-jar"
tar -xJf "$servers"/postgres-jar/*.txz -C "$servers/postgres"
```

The program is `$servers/postgres/bin/postgres`.

#### MySQL

1. Download the compressed TAR archive for macOS from
   [MySQL Community Server](https://dev.mysql.com/downloads/mysql/), or an older version from the
   [archives](https://downloads.mysql.com/archives/community/). MySQL 5.7 has only a version for
   Intel. It runs with Rosetta.
2. Compare the output of `md5 <archive>` with the checksum on the page.
3. Extract the archive to `$servers/mysql`.

   ```sh
   mkdir "$servers/mysql"
   tar -xzf <archive> -C "$servers/mysql" --strip-components 1
   ```

The program is `$servers/mysql/bin/mysqld`. If it does not find its libraries, create links to
`../lib/*.dylib` in the folder `bin`.

#### MariaDB

MariaDB has no archive for macOS. The project mariaDB4j publishes one on Maven Central.

```sh
version=11.4.5
name=mariaDB4j-db-macos-arm64
url=https://repo1.maven.org/maven2/ch/vorburger/mariaDB4j/$name/$version/$name-$version.jar
curl -fL "$url" -o "$servers/mariadb.jar"
echo "$(curl -fsL "$url.sha1")  $servers/mariadb.jar" | shasum -c
unzip -q "$servers/mariadb.jar" -d "$servers/mariadb"
chmod +x "$servers"/mariadb/ch/vorburger/mariadb4j/*/osx/{bin,scripts}/*
```

The program is `bin/mariadbd` in the folder `osx`. Set `YOROZU_TEST_MYSQLD` to its path.

#### SQL Server

SQL Server runs only on Linux and Windows. Use a server for tests, for example in a container. The
user needs the permission to create databases. The tests create databases with names that start with
`yorozu_test_`, and delete them.

## Speed

This command prints how long the usual operations take. It needs the MySQL and the PostgreSQL
server. The tests `speed::of_suggestions`, `speed::of_comparisons`, and `speed::of_sqlite` need no
server.

```sh
cargo test --release -p yorozu_core --test integration speed:: -- --ignored --nocapture --test-threads 1
```

This command measures the functions for SQL text with a script of about 1 MB:

```sh
cargo run --release -p yorozu_sql --example measure
```

## Images

This command draws the images of the documentation without a visible window:

```sh
cargo run -p yorozu --example screenshots -- docs/images
```

A name after the folder limits the images, such as `table`. To draw also the states that the
documentation does not show, select another folder:

```sh
cargo run -p yorozu --example screenshots -- target/screenshots --all
```

The images show invented databases, so they contain no data of your Mac.
