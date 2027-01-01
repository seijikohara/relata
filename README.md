<div align="center">

<img src="docs/images/icon.png" alt="Icon of Yorozu" width="112">

# Yorozu

**A database client that shows your edits as commands before it applies them**

[![CI](https://github.com/seijikohara/yorozu/actions/workflows/ci.yml/badge.svg?branch=develop)](https://github.com/seijikohara/yorozu/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/seijikohara/yorozu?label=release)](https://github.com/seijikohara/yorozu/releases/latest)
[![macOS 14 or later](https://img.shields.io/badge/macOS-14_or_later-blue)](#install)
[![License](https://img.shields.io/github/license/seijikohara/yorozu)](LICENSE)

[Install](#install) | [First steps](#first-steps) | [Supported databases](#supported-databases) | [Privacy](#privacy) | [Performance](#performance) | [Limits](#limits) | [User guide](docs/guide.md) | [Contribute](CONTRIBUTING.md)

</div>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/review-dark.png">
  <img src="docs/images/review-light.png" alt="A sheet with three edits of the table order_items. The left side lists the old and the new values, and the right side shows the SQL that applies the edits.">
</picture>

Yorozu is a client for databases and search engines, for Macs with Apple silicon.

| Kind of database | Products |
| --- | --- |
| Relational | MySQL, MariaDB, PostgreSQL, SQLite, and SQL Server |
| Document | MongoDB and DynamoDB |
| Wide-column | Cassandra |
| Graph | Neo4j |
| Key-value | Redis and Valkey |
| Search engine | Elasticsearch and OpenSearch |

- **Review before you write:** Yorozu collects your edits of rows, documents, items, nodes, relationships, and keys. A sheet lists the old and the new values, and shows the commands that apply the edits.
- **Conflicts:** Each command contains the values that you saw. If another user changed a value in the meantime, the server refuses the edit, and Yorozu shows the difference.
- **Protected connections:** A protected connection starts read-only. To change data, you type the name of the connection, and Yorozu allows changes for 15 minutes.
- **Tables:** Follow a foreign key in both directions. A trail above the rows shows your path and leads back.
- **Documents:** See the documents of a collection or an index as a table, a tree, or text. The items of DynamoDB and the rows of Cassandra have the same views. The filter uses the syntax of the database.
- **Graphs:** Edit nodes and relationships. A result of Cypher appears as a diagram, and you can add the neighbors of a node.
- **Keys:** See the keys as a list or as a tree. Yorozu shows the type, the expiry, and the size of each key.
- **Editor for commands:** Run SQL, Cypher, CQL, PartiQL, commands of `mongosh`, commands of Redis, and requests to DynamoDB or a search engine. The editor offers completion, several results, and a searchable history.
- **Comparison:** Compare the rows of two tables or two SQL results, also from different connections. Yorozu marks each value that differs.
- **Files:** Export rows, documents, and keys. Import CSV and TSV files into a table after a check of all values.

The Japanese word *yorozu* means "all kinds of things".

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/table-dark.png">
  <img src="docs/images/table-light.png" alt="The rows of the table order_items, with an updated, a deleted, and a new row. A trail above the rows leads from customers to orders and order_items.">
</picture>

## Install

| Requirement | Value |
| --- | --- |
| Mac | Apple silicon. Yorozu does not support an Intel processor. |
| macOS | 14 or later. Development and tests use macOS 26, and earlier versions are untested. |

### Install with Homebrew

1. Run the command:

   ```sh
   brew install --cask seijikohara/tap/yorozu
   ```

2. [Approve the app](#approve-the-app).

| Task | Command |
| --- | --- |
| Update the app | `brew upgrade --cask yorozu` |
| Remove the app | `brew uninstall --cask yorozu` |
| Remove the app, your connections, your history, and your settings | `brew uninstall --zap --cask yorozu` |
| Install the nightly build | `brew install --cask seijikohara/tap/yorozu@nightly` |
| Update the nightly build | `brew upgrade --cask yorozu@nightly` |

- **Release:** The cask contains a new release within one day.
- **Nightly build:** The build contains the latest commit of the `develop` branch. `brew upgrade` skips the build unless you name the cask, because the build has no version.
- **One cask:** You can install only one of the two casks at the same time.

### Install without Homebrew

1. Download a build:

   | Build | Content | Download |
   | --- | --- | --- |
   | Release | The latest release, from the `main` branch | [`Yorozu-arm64.zip`](https://github.com/seijikohara/yorozu/releases/latest/download/Yorozu-arm64.zip) |
   | Nightly | The latest commit of the `develop` branch | [`Yorozu-nightly-arm64.zip`](https://github.com/seijikohara/yorozu/releases/download/nightly/Yorozu-nightly-arm64.zip) |

2. Open the archive.
3. Move **Yorozu** to the **Applications** folder.
4. [Approve the app](#approve-the-app).

> [!NOTE]
> Yorozu does not update itself. To update the app, repeat the steps.

### Approve the app

macOS blocks the first start of Yorozu, because Apple has not notarized the app.

- **Reason:** The notarization needs a paid Apple Developer account, which the project does not have.
- **Repetition:** macOS asks again after each update, because macOS cannot recognize two builds as the same app.

> [!IMPORTANT]
> Approve the app only if you trust the repository.

1. Open **Yorozu**. macOS shows a warning.
2. In the warning, select **Done**, not **Move to Trash**.
3. Open **System Settings** > **Privacy & Security**.
4. Under **Security**, select **Open Anyway** next to the message about Yorozu. The button disappears about one hour after step 1.
5. Enter your login password.

Apple describes the steps in [Safely open apps on your Mac](https://support.apple.com/en-us/102445).

### Verify the download

GitHub signs a record of the origin of each build.
Before you open the archive, run the command to make sure that the repository produced your download:

```sh
gh attestation verify Yorozu-arm64.zip --repo seijikohara/yorozu
```

- **Nightly build:** Use the name of the nightly archive, `Yorozu-nightly-arm64.zip`.
- **Error:** If the command reports an error, delete the archive, and download the archive again.

## First steps

| Goal | Action |
| --- | --- |
| Open a SQLite file | Drop the file on the window, or press <kbd>⌘O</kbd>. |
| Add a connection to a server | Press <kbd>⌘N</kbd>. You can paste the URL of the server. |
| Protect a connection | Select **Reject statements that change data** in the settings of the connection. |
| Open a table, a collection, a label, or the keys | Click the name in the sidebar, or press <kbd>⌘K</kbd> and type the name. |
| Follow a foreign key | <kbd>⌘</kbd>-click the value. |
| Edit a value | Double-click the cell, and press <kbd>Return</kbd> to accept the new value. |
| Edit a value with several lines | Double-click the cell, and press <kbd>⌘Return</kbd> in the panel to accept the new value. |
| Review and apply your edits | Press <kbd>⌘S</kbd>. |
| Write a command | Press <kbd>⌘T</kbd>. |
| Run the command at the cursor | Press <kbd>⌘Return</kbd>. |
| See an earlier command | Press <kbd>⌘Y</kbd>. |
| Compare two tables | Press <kbd>⇧⌘D</kbd>. |
| Find a command of the app | Press <kbd>⌘K</kbd>. |

The [user guide](docs/guide.md) explains all pages, the work with each kind of database, the settings, and all keyboard shortcuts.
The menus list the other functions with their keyboard shortcuts.

## Supported databases

| Database | Supported versions | Tested versions |
| --- | --- | --- |
| MySQL | 5.7 or later | 5.7.31, 8.4.7, and 26.10.0 |
| MariaDB | No fixed minimum | 11.4.5 |
| PostgreSQL | 12 or later | 12.10 and 19.0 |
| SQLite | 3 | The version in the app |
| SQL Server | 2016 or later | Not tested with a server |
| MongoDB | 4.4 or later | 8.3. Most tests also ran with 4.4.30. |
| DynamoDB | The service of Amazon | Not tested with the service. The tests use Moto 5.2.7, which imitates the service. |
| Cassandra | 4.0 or later | 5.0.9 with one server |
| Neo4j | 5.25 or later. Edits of nodes and relationships need 5.26 or later. | 2026.11, 5.26, and 5.25 |
| Redis | 6.0 or later | 8.12.2. Most tests also ran with 7.2.17 and 6.0.20. |
| Valkey | No fixed minimum | 9.2.2 |
| Elasticsearch | 7.12 or later | Not tested with a server |
| OpenSearch | 2.4 or later | 3.10.1 |

- **Neo4j:** Yorozu uses the HTTP interface of the server, with the port 7474 or 7473. If you paste a `bolt://` or `neo4j://` address, Yorozu replaces the port 7687.
- **MongoDB:** The forms `mongodb://` and `mongodb+srv://` work. Yorozu signs in with a user name and a password (SCRAM), or without a user.
- **DynamoDB:** Yorozu signs each request with an access key. A command such as `aws configure export-credentials` can supply a [temporary key](docs/guide.md#connect-to-dynamodb).
- **Cassandra:** Yorozu uses the native protocol, with the port 9042 by default. Yorozu signs in with a user name and a password, or without a user.
- **Elasticsearch and OpenSearch:** Yorozu uses the REST API, with the port 9200 by default. Yorozu signs in with a user name and a password, with an API key, or without a user.
- **Amazon Aurora:** Aurora uses the protocols of MySQL and PostgreSQL. Nobody has tested Yorozu with Aurora.
- **Cloud services:** Nobody has tested Yorozu with MongoDB Atlas, Neo4j AuraDB, Elastic Cloud, and Amazon OpenSearch Service.

## Privacy

Yorozu contains no account, no telemetry, and no search for updates.
Yorozu opens network connections only to your databases and SSH servers.

The guide lists [all files with your data](docs/guide.md#what-yorozu-stores), and explains how to delete the data.

- **Passwords:** The macOS Keychain stores the passwords, the API keys, and the secret access keys. The files, the history, and the log of Yorozu do not contain the passwords that you enter in the password field.
- **Connections:** `~/Library/Application Support/Yorozu/` contains the addresses, the user names, the IDs of the access keys, the startup SQL, and the password commands.
- **History:** The same folder contains the last 1,000 commands from the editors. Yorozu replaces a password after words such as `IDENTIFIED BY`, `PASSWORD`, and `AUTH` with `<hidden>`. All other values stay in the command, for example a password in the values of an `INSERT`.
- **History of requests:** In a request to a search engine, Yorozu also replaces the values of fields such as `password` and `api_key`. If a command for DynamoDB contains the name `SecretAccessKey` or `SessionToken`, Yorozu replaces the other names and all values of the command. Only the name of the table and the options of the API stay.
- **Addresses in the history:** The password in an address such as `https://user:password@host` also becomes `<hidden>`, except in a command for Redis or Valkey.
- **Open editors:** The same folder contains the text of the open editors, including the passwords in the text.
- **Settings:** The user defaults of macOS contain the settings of the app and the position of the window.
- **Links:** The link **Yorozu on GitHub** opens your browser.

> [!WARNING]
> Redis, Valkey, Neo4j, Cassandra, Elasticsearch, and OpenSearch receive your password or your API key as readable text if the encryption is off. Turn on the encryption, or use an SSH tunnel, unless the server runs on your Mac.

## Performance

| State | Measurement | Value |
| --- | --- | --- |
| Open SQLite database | Memory | 28 MB |
| Open SQLite database without use | CPU time in 10 min | 0.01 s |
| On the disk | Size of the app | 46 MB |

<details>
<summary>Conditions of the measurement</summary>

- **Build:** A release build on January 1, 2027
- **Mac:** Apple M2 Pro with 32 GB of memory and macOS 26.7.5
- **Memory:** The physical footprint that the command `footprint` reports
- **Database:** Two tables with 12,000 rows in total
- **Display:** The display slept during the measurement.

</details>

## Limits

### Edits

- **Tables without a key:** You cannot edit a table that has no primary key and no unique index without `NULL`, because Yorozu cannot identify a row.
- **Undo:** Yorozu offers to [undo applied edits](docs/guide.md#undo-applied-changes) for 8 seconds. The offer is missing if the server cannot restore the earlier state exactly.
- **Servers without transactions:** Cassandra, Elasticsearch, OpenSearch, and a single server of MongoDB have no transaction for several edits. If an edit fails, the earlier edits of the sheet [stay](docs/guide.md#review-and-apply-the-changes).
- **Search engines:** Some documents are [read-only, or you cannot undo their deletion](docs/guide.md#limits-of-elasticsearch-and-opensearch).
- **DynamoDB and Cassandra:** Some [items](docs/guide.md#limits-of-dynamodb) and [rows](docs/guide.md#limits-of-cassandra) are read-only.
- **Commands in an editor:** Yorozu runs a command directly. You see no review, and you cannot undo the command.
- **Large imports:** You cannot undo the [import of a file](docs/guide.md#import-a-csv-or-tsv-file) with more than 1,000 rows.

### Protection

- **Purpose:** A protected connection prevents mistakes, and does not replace the permissions of the database. For production, also use a database user that can only read.
- **Method:** The [method of the protection](docs/guide.md#differences-between-the-products) depends on the product. SQL Server, MongoDB, DynamoDB, Cassandra, Redis, Valkey, Elasticsearch, and OpenSearch have no read-only mode, so Yorozu examines each command.

### Servers

- **SQL Server, Aurora, and Elasticsearch:** Nobody has tested Yorozu with the three servers. The tests for SQL Server and Elasticsearch cover only the parts that need no server.
- **DynamoDB:** Nobody has tested Yorozu with the service of Amazon.
- **Price of DynamoDB:** Amazon bills each reading. Some functions [read a complete table](docs/guide.md#limits-of-dynamodb).
- **Window and servers:** The tests of the window use SQLite and invented servers. The tests with real servers cover only the database engine.
- **Clusters of Redis and Valkey:** Yorozu shows the keys of the connected server, not the keys of the complete cluster.
- **Path in the address:** Yorozu uses only the host and the port of a search engine. A reverse proxy with a path, such as `/search`, does not work.
- **Clusters of MongoDB, Neo4j, and Cassandra:** Nobody has tested a sharded cluster of MongoDB, a cluster of Neo4j, or a cluster of Cassandra with several servers.
- **Sign-in to MongoDB:** Yorozu does not support X.509 certificates, AWS, OIDC, and Kerberos.
- **`mongosh`:** The editor accepts [certain operations](docs/guide.md#commands-of-mongodb), not JavaScript.

### Scope

- **Comparison:** Yorozu compares only SQL databases, and up to 100,000 rows of each side.
- **Not included:** Yorozu has no diagrams of the tables, no backups, and no management of database users.
- **Earlier versions:** Yorozu 2026.12.31-3 and earlier versions cannot read the connections to MongoDB, Neo4j, and Redis. Yorozu 2026.12.31-4 and earlier versions cannot read the connections to Elasticsearch and OpenSearch. Yorozu 2027.01.01-5 and earlier versions cannot read the connections to DynamoDB and Cassandra.
- **Connections in an earlier version:** An earlier version moves the connections that it cannot read to a file with the name `connections-damaged-…json`.
- **Language:** The app is available only in English.

## Prior art

| Project | Idea |
| --- | --- |
| [DbGate](https://github.com/dbgate/dbgate) | Edits of a table become a script that the user reads first, and foreign keys lead to other tables |
| [DBeaver](https://github.com/dbeaver/dbeaver) | One client for many kinds of databases |

Yorozu is an independent project and contains no code from the listed products.

## License

- **Yorozu:** [MIT license](LICENSE)
- **Dependencies:** The app contains the licenses in `Contents/Resources/ThirdPartyLicenses.txt`.
