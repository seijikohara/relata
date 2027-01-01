# Development

The document is for developers who change Yorozu. The sections describe the checks, the tests with real servers, the measurements, and the images.

[Checks](#checks) | [Tests with a server](#tests-with-a-server) | [Measure the speed](#measure-the-speed) | [Draw the images](#draw-the-images)

## Checks

The CI runs the four commands. Run the commands before each commit.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
```

- **Tests without a server:** `cargo test` runs the unit tests, the tests with SQLite, and the tests of the window.
- **Invented servers:** The tests of the window use the invented servers in `crates/yorozu/examples/screenshots/stores`.

## Tests with a server

The tests in `crates/yorozu_core/tests/integration` also use real servers. The tests do not run by default, because they need programs that the repository does not contain.

### Run the tests on GitHub

The workflow [`servers.yml`](../.github/workflows/servers.yml) runs the tests on Linux for each pull request and for each commit on `develop`.

- **Servers:** The workflow takes MySQL and PostgreSQL from the image of the runner, and the other servers from their official container images.
- **SQL Server and Elasticsearch:** The workflow does not start the two servers, because a person must accept the license terms. The repository contains no tests with a real Elasticsearch server.
- **DynamoDB:** The workflow uses Moto, a server that imitates DynamoDB. The repository contains no tests with the service of Amazon, and none with DynamoDB Local, because a person must accept its license terms.
- **Cassandra:** The tests use a cluster with one node.
- **Speed:** The workflow does not run the measurements of the speed.

### Run the tests on your Mac

1. [Get the servers](#get-the-servers) that you want to test.
2. Set the variable of each server:

   | Variable | Value | Tests |
   | --- | --- | --- |
   | `YOROZU_TEST_MYSQLD` | The path of `mysqld` or `mariadbd` | `mysql::` |
   | `YOROZU_TEST_POSTGRES` | The path of `postgres`. `initdb` must be in the same folder. | `postgres::`, `tunnel::`, `sign_in::` |
   | `YOROZU_TEST_SQL_SERVER_HOST`, `_PORT`, `_USER`, `_PASSWORD` | A running SQL Server | `sql_server::` |
   | `YOROZU_TEST_MONGOD` | The path of `mongod` | `stores::mongo::` |
   | `YOROZU_TEST_REDIS` | The path of `redis-server` with TLS | `stores::redis::` |
   | `YOROZU_TEST_REDIS_MODULES` | The folder with `rejson.so`, `redisearch.so`, `redistimeseries.so`, and `redisbloom.so` for the same version | `stores::redis::` |
   | `YOROZU_TEST_VALKEY` | The path of `valkey-server` with TLS | `stores::redis::` |
   | `YOROZU_TEST_NEO4J` | The folder of Neo4j with `bin/neo4j`. The server needs Java 21 or later. | `stores::neo4j::` |
   | `YOROZU_TEST_OPENSEARCH` | The folder of OpenSearch with `bin/opensearch` and its own Java in `jdk`. The plugin `opensearch-security` must be present. | `stores::search::` |
   | `YOROZU_TEST_MOTO` | The path of `moto_server` from the Python package `moto[dynamodb,server]`. Moto imitates DynamoDB. | `stores::dynamodb::` |
   | `YOROZU_TEST_CASSANDRA` | The folder of Apache Cassandra 5 with `bin/cassandra`, its settings in `conf`, and Java 17 in `jdk` | `stores::cassandra::` |

3. Run the tests of the server:

   ```sh
   YOROZU_TEST_POSTGRES="$servers/postgres/bin/postgres" \
     cargo test -p yorozu_core --test integration postgres:: -- --ignored
   ```

- **Life of a server:** The tests start their own servers, except for SQL Server. Each server listens on a free port of `127.0.0.1`, keeps its data in a temporary folder, and ends together with the tests.
- **Protection:** The tests `protection::` try to change data through a protected connection. The test `protection::of_my_server_stops_hidden_changes` needs MySQL, and `protection::of_postgre_server_stops_hidden_changes` needs PostgreSQL.
- **SSH tunnel:** The tests `tunnel::` start `/usr/sbin/sshd` with temporary keys. The tests do not read `~/.ssh`, and **Remote Login** can stay off.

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

1. Download the compressed TAR archive for macOS from [MySQL Community Server](https://dev.mysql.com/downloads/mysql/). The [archives](https://downloads.mysql.com/archives/community/) contain the older versions.
2. Compare the output of `md5 <archive>` with the checksum on the page.
3. Extract the archive to `$servers/mysql`:

   ```sh
   mkdir "$servers/mysql"
   tar -xzf <archive> -C "$servers/mysql" --strip-components 1
   ```

- **Program:** The program is `$servers/mysql/bin/mysqld`.
- **Missing libraries:** If the program does not find its libraries, create links to `../lib/*.dylib` in the folder `bin`.
- **MySQL 5.7:** The version exists only for Intel processors, and runs with Rosetta.

#### MariaDB

MariaDB has no archive for macOS. The project mariaDB4j publishes an archive on Maven Central.

```sh
version=11.4.5
name=mariaDB4j-db-macos-arm64
url=https://repo1.maven.org/maven2/ch/vorburger/mariaDB4j/$name/$version/$name-$version.jar
curl -fL "$url" -o "$servers/mariadb.jar"
echo "$(curl -fsL "$url.sha1")  $servers/mariadb.jar" | shasum -c
unzip -q "$servers/mariadb.jar" -d "$servers/mariadb"
chmod +x "$servers"/mariadb/ch/vorburger/mariadb4j/*/osx/{bin,scripts}/*
```

The program is `bin/mariadbd` in the folder `osx`. Set `YOROZU_TEST_MYSQLD` to the path of the program.

#### SQL Server

SQL Server runs only on Linux and Windows. Use a server for tests, for example in a container.

- **Permission:** The user needs the permission to create databases.
- **Databases:** The tests create databases with names that start with `yorozu_test_`, and delete the databases.

#### MongoDB, Neo4j, Redis, Valkey, OpenSearch, Moto, and Cassandra

Nobody has run the tests with the seven servers on a Mac. The workflow `servers.yml` is the tested way.

## Measure the speed

The command prints the time of the usual operations, and needs the MySQL and the PostgreSQL server:

```sh
cargo test --release -p yorozu_core --test integration speed:: -- --ignored --nocapture --test-threads 1
```

The tests `speed::of_suggestions`, `speed::of_comparisons`, and `speed::of_sqlite` need no server.

The next command measures the functions for SQL text with a script of about 1 MB:

```sh
cargo run --release -p yorozu_sql --example measure
```

## Draw the images

The command draws the images of the documentation without a visible window:

```sh
cargo run -p yorozu --example screenshots -- docs/images
```

- **One image:** A name after the folder limits the images, such as `table`.
- **Content:** The images show invented databases, and contain no data of your Mac.

The next command also draws the states that the documentation does not show:

```sh
cargo run -p yorozu --example screenshots -- target/screenshots --all
```

The option `--small` draws the same states in the smallest window with the largest text.
