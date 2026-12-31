<div align="center">

<img src="docs/images/icon.png" alt="Icon of Yorozu" width="112">

# Yorozu

**A database client that shows your edits as commands before it applies them**

[![CI](https://github.com/seijikohara/yorozu/actions/workflows/ci.yml/badge.svg?branch=develop)](https://github.com/seijikohara/yorozu/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/seijikohara/yorozu?label=release)](https://github.com/seijikohara/yorozu/releases/latest)
[![macOS 14 or later](https://img.shields.io/badge/macOS-14_or_later-blue)](#install)
[![License](https://img.shields.io/github/license/seijikohara/yorozu)](LICENSE)

[Install](#install) | [First steps](#first-steps) | [Supported databases](#supported-databases) | [Performance](#performance) | [Limits](#limits) | [Contribute](CONTRIBUTING.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/review-dark.png">
  <img src="docs/images/review-light.png" alt="A sheet with three edits of the table order_items. The left side lists the old and the new values, and the right side shows the SQL that applies the edits.">
</picture>

</div>

Yorozu is a client for databases and search engines, for Macs with Apple silicon.

| Kind of database | Products |
| --- | --- |
| Relational | MySQL, MariaDB, PostgreSQL, SQLite, and SQL Server |
| Document | MongoDB |
| Graph | Neo4j |
| Key-value | Redis and Valkey |
| Search engine | Elasticsearch and OpenSearch |

- **Review before you write:** Yorozu collects your edits of rows, documents, nodes, relationships, and keys. A sheet lists the old and the new values, and shows the commands that apply the edits.
- **Conflicts:** Each command contains the values that you saw. If another user changed a value in the meantime, the server refuses the edit, and Yorozu shows the difference.
- **Protected connections:** A protected connection starts read-only. To change data, you type the name of the connection, and Yorozu allows changes for 15 minutes.
- **Tables:** Follow a foreign key in both directions. A trail above the rows shows your path and leads back.
- **Documents:** See the documents of a collection or an index as a table, a tree, or text. The filter uses the syntax of the database.
- **Graphs:** Edit nodes and relationships. A result of Cypher appears as a diagram, and you can add the neighbors of a node.
- **Keys:** See the keys as a list or as a tree. Yorozu shows the type, the expiry, and the size of each key.
- **Editor for commands:** Run SQL, Cypher, commands of `mongosh`, commands of Redis, and requests to a search engine. The editor offers completion, several results, and a searchable history.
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

### Change from Relata

Relata is the earlier name of Yorozu.

1. Quit Relata.
2. Install Yorozu:

   | Installation of Relata | Action |
   | --- | --- |
   | The cask `relata` | Run `brew trust --cask seijikohara/tap/yorozu`, and then `brew upgrade --cask yorozu`. |
   | The cask `relata@nightly` | Run `brew trust --cask seijikohara/tap/yorozu@nightly`, and then `brew upgrade --cask yorozu@nightly`. |
   | Without Homebrew | Download Yorozu, and move **Relata** to the Trash. |

3. [Approve the app](#approve-the-app).

Homebrew needs the trust of the new cask, because you trusted only the old name. The upgrade replaces the old app.

Yorozu takes over the data of Relata:

- **Connections, history, and settings:** Yorozu copies the data at the first start. The old files stay in `~/Library/Application Support/Relata/`.
- **Passwords:** At the first connection, macOS asks whether Yorozu can read the password of Relata. Select **Allow**.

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

The menus list the other functions with their keyboard shortcuts.

## Work with tables and SQL

### Write SQL

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/sql-dark.png">
  <img src="docs/images/sql-light.png" alt="An editor with two SQL statements, and the rows of the first statement below the editor">
</picture>

| Goal | Action |
| --- | --- |
| Run the statement at the cursor | Press <kbd>⌘Return</kbd>. |
| Run all statements | Press <kbd>⇧⌘Return</kbd>. |
| Stop the running statement | Press <kbd>⌘.</kbd>. |
| See how the server runs a statement | Press <kbd>⌥⌘E</kbd>. |
| Format the statements | Press <kbd>⇧⌘F</kbd>. |
| Complete a name | Press <kbd>⌃Space</kbd>. |
| Write the rows of a result to a file | Press <kbd>⇧⌘E</kbd>. |

Yorozu asks a question before a statement that can change or delete many rows, such as a `DELETE` without a condition.

### Compare two tables

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/compare-dark.png">
  <img src="docs/images/compare-light.png" alt="A comparison of the table products in two databases. The list contains three changed rows, two rows of the first database, and one row of the second database.">
</picture>

1. Press <kbd>⇧⌘D</kbd>.
2. Select the connection and the table of each side. For the result of a statement, select **SQL**.
3. Select the columns that identify a row under **Key**.
4. Click **Compare**.

**Structure** compares the columns, the indexes, and the foreign keys of the two tables.

### Exchange rows with files

| Goal | Action |
| --- | --- |
| Write the rows of a table or a result | Press <kbd>⇧⌘E</kbd>. Yorozu writes CSV, TSV, JSON, Markdown, or `INSERT` statements. |
| Read a CSV or TSV file into a table | Click **Import…** above the rows. Yorozu checks all values before the first change. |

## Work with documents, graphs, and keys

### Edit documents of MongoDB

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/documents-dark.png">
  <img src="docs/images/documents-light.png" alt="The documents of the collection orders as a table. The panel on the right shows the selected document as a tree.">
</picture>

| Goal | Action |
| --- | --- |
| Filter the documents | Type a condition in the field above the table, for example `{price: {$gt: 20}}`. |
| Edit one value | Double-click the cell. |
| Edit the complete document | Click **Edit** in the panel, change the text, and press <kbd>⌘Return</kbd>. |
| Add a document | Press <kbd>⇧⌘N</kbd>. |
| See the fields, the indexes, and the options | Select **Structure**. |
| Write the documents to a file | Press <kbd>⇧⌘E</kbd>. Yorozu writes JSON, NDJSON, or CSV. |

### Search documents of Elasticsearch and OpenSearch

| Goal | Action |
| --- | --- |
| Open an index, an alias, or a data stream | Click the name in the sidebar. |
| Filter the documents with the syntax of Lucene | Type a condition in the field above the table, for example `status:open AND total:>100`. |
| Filter the documents with a query in JSON | Type the query in the same field, for example `{"term": {"status": "open"}}`. |
| Edit one value | Double-click the cell. |
| See the fields and the settings of an index | Select **Structure**. |
| Send a request to the server | Press <kbd>⌘T</kbd>, and write the request, for example `GET /_cat/indices`. The JSON of a request starts on the next line. |

### Explore a graph of Neo4j

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/graph-dark.png">
  <img src="docs/images/graph-light.png" alt="A diagram with a customer, products, and categories. The panel on the right shows the properties of the selected node.">
</picture>

| Goal | Action |
| --- | --- |
| Open the nodes of a label or the relationships of a type | Click the name in the sidebar. |
| See a node with the neighbors as a diagram | Right-click the node in the table, and select **Show in graph**. |
| Add the neighbors of a node to the diagram | Select the node, and click **Expand**. |
| See a result of Cypher as a diagram | Return nodes and relationships, for example `MATCH p = (a)-[]->(b) RETURN p LIMIT 50`. |

### Edit keys of Redis and Valkey

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/keys-dark.png">
  <img src="docs/images/keys-light.png" alt="A list of keys with their types, expiries, and sizes. The right side shows the fields of the selected hash.">
</picture>

| Goal | Action |
| --- | --- |
| Find keys | Type a pattern in the field above the list, for example `session:*`. |
| See the keys as a tree | Select **Tree**. The colons of the names separate the levels. |
| Edit an element of a hash, a list, a set, or a sorted set | Double-click the cell. |
| Change the expiry of a key | Click the expiry of the open key. |
| Write the selected keys to a file | Press <kbd>⇧⌘E</kbd>. Yorozu writes JSON. |

## Supported databases

| Database | Supported versions | Tested versions |
| --- | --- | --- |
| MySQL | 5.7 or later | 5.7.31, 8.4.7, and 26.10.0 |
| MariaDB | No fixed minimum | 11.4.5 |
| PostgreSQL | 12 or later | 12.10 and 19.0 |
| SQLite | 3 | The version in the app |
| SQL Server | 2016 or later | Not tested with a server |
| MongoDB | 4.4 or later | 8.3. Most tests also ran with 4.4.30. |
| Neo4j | 5.25 or later. Edits of nodes and relationships need 5.26 or later. | 2026.11, 5.26, and 5.25 |
| Redis | 6.0 or later | 8.12.2. Most tests also ran with 7.2.17 and 6.0.20. |
| Valkey | No fixed minimum | 9.2.2 |
| Elasticsearch | 7.12 or later | Not tested with a server |
| OpenSearch | 2.4 or later | 3.10.1 |

- **Neo4j:** Yorozu uses the HTTP interface of the server, with the port 7474 or 7473. If you paste a `bolt://` or `neo4j://` address, Yorozu replaces the port 7687.
- **MongoDB:** The forms `mongodb://` and `mongodb+srv://` work. Yorozu signs in with a user name and a password (SCRAM), or without a user.
- **Elasticsearch and OpenSearch:** Yorozu uses the REST API, with the port 9200 by default. Yorozu signs in with a user name and a password, with an API key, or without a user.
- **Amazon Aurora:** Aurora uses the protocols of MySQL and PostgreSQL. Nobody has tested Yorozu with Aurora.
- **Cloud services:** Nobody has tested Yorozu with MongoDB Atlas, Neo4j AuraDB, Elastic Cloud, and Amazon OpenSearch Service.

## Privacy

Yorozu contains no account, no telemetry, and no search for updates.
Yorozu opens network connections only to your databases and SSH servers.

- **Passwords:** The macOS Keychain stores the passwords and the API keys. The files, the history, and the log of Yorozu do not contain the passwords that you enter in the password field.
- **Connections:** `~/Library/Application Support/Yorozu/` contains the addresses, the user names, the startup SQL, and the password commands.
- **History:** The same folder contains the last 1,000 commands from the editors. Yorozu replaces a password after words such as `IDENTIFIED BY`, `PASSWORD`, and `AUTH` with `<hidden>`. All other values stay in the command, for example a password in the values of an `INSERT`.
- **History of requests:** In a request to a search engine, Yorozu also replaces the values of fields such as `password` and `api_key`.
- **Addresses in the history:** The password in an address such as `https://user:password@host` also becomes `<hidden>`, except in a command for Redis or Valkey.
- **Open editors:** The same folder contains the text of the open editors, including the passwords in the text.
- **Settings:** The user defaults of macOS contain the settings of the app and the position of the window.
- **Links:** The link **Yorozu on GitHub** opens your browser.

> [!WARNING]
> Redis, Valkey, Neo4j, Elasticsearch, and OpenSearch receive your password or your API key as readable text if the encryption is off. Turn on the encryption, or use an SSH tunnel, unless the server runs on your Mac.

## Performance

| State | Measurement | Value |
| --- | --- | --- |
| Open SQLite database | Memory | 28 MB |
| Open SQLite database without use | CPU time in 10 min | 0.01 s |
| On the disk | Size of the app | 44 MB |

<details>
<summary>Conditions of the measurement</summary>

- **Build:** A release build on December 31, 2026
- **Mac:** Apple M2 Pro with 32 GB of memory and macOS 26.7.5
- **Memory:** The physical footprint that the command `footprint` reports
- **Database:** Two tables with 12,000 rows in total
- **Display:** The display slept during the measurement.

</details>

## Limits

### Edits

- **Tables without a key:** You cannot edit a table that has no primary key and no unique index without `NULL`, because Yorozu cannot identify a row.
- **Undo:** Yorozu offers to undo applied edits for 8 seconds. The offer is missing if the server cannot restore the earlier state exactly.
- **Deleted rows of other tables:** Yorozu cannot restore rows that the database deleted or changed because of your deletion.
- **MongoDB without a replica set:** A single server has no transactions. If an edit fails, the earlier edits of the sheet stay, and Yorozu shows how many edits the server applied.
- **Elasticsearch and OpenSearch:** The servers have no transactions. If an edit fails, the earlier edits of the sheet stay, and Yorozu shows how many edits the server applied.
- **Data streams:** You cannot undo the deletion of a document from an earlier index of the stream, because only the newest index accepts new documents. The limit applies to all indexes while a rollover waits for the next document.
- **Indexes of a data stream:** If you open an index of a data stream directly or through an alias, you cannot undo a deletion. The server accepts new documents only through the stream.
- **Address of a document:** You cannot edit `_index`, `_id`, and `_routing`, because the three fields identify the document.
- **Incomplete documents:** Yorozu refuses to edit a document if the index does not store the complete `_source`. The edit would delete the missing fields.
- **Hidden fields:** Yorozu cannot detect fields that the permissions of a search engine hide from you. An edit of the document deletes the hidden fields.
- **Views and time series:** The documents of a view or a time series are read-only, because MongoDB does not change single documents of either.
- **Large values:** You can edit up to 1,000 bytes in a cell, and up to 1 MiB of a key in the panel. For a larger value, use the editor for commands.
- **Commands in an editor:** Yorozu runs a command directly. You see no review, and you cannot undo the command.
- **Review:** The sheet shows the first 300 edits, and applies all of them.
- **Large imports:** Yorozu writes a file with more than 1,000 rows directly, in one transaction. You cannot undo the import.

### Protection

- **Purpose:** A protected connection prevents mistakes, and does not replace the permissions of the database. For production, also use a database user that can only read.
- **SQL Server:** SQL Server has no read-only transactions. Yorozu rejects a change by the text of the statement, and rolls back a change that Yorozu did not recognize.
- **MongoDB:** MongoDB has no read-only sessions. Yorozu sends only commands from a list of reading commands.
- **Elasticsearch and OpenSearch:** The servers have no read-only sessions. Yorozu sends only requests from a list of reading requests, and SQL that starts with `SELECT`, `SHOW`, `DESCRIBE`, or `EXPLAIN`.
- **Redis and Valkey:** The servers have no read-only mode. Yorozu uses the list of commands that the server reports, and refuses unknown commands and scripts.

### Results

- **Editor:** A result pauses after 1,000 rows by default. You can load more rows, or change the limit.
- **Columns:** The table of a document result shows up to 200 columns.
- **Delay of a search:** Elasticsearch and OpenSearch find a changed document only after the refresh interval of the index. Yorozu refreshes the index after your edits from the sheet.
- **Long lists of OpenSearch:** Before version 3.3, a list ends after 10,000 documents, because the server has no unique order for more documents.
- **Order by a text field:** A search engine cannot order the documents by a field of the type `text`, unless the field has a `keyword` form or `fielddata`.
- **Diagrams:** A diagram shows up to 500 nodes and 2,000 relationships. **Expand** adds up to 50 relationships.
- **Comparison:** Yorozu compares up to 100,000 rows of each side, and compares only SQL results.
- **Colors in SQL:** The editor does not color some words, such as `AS` and `AND`.

### Servers

- **SQL Server, Aurora, and Elasticsearch:** Nobody has tested Yorozu with the three servers. The tests for SQL Server and Elasticsearch cover only the parts that need no server.
- **Window and servers:** The tests of the window use SQLite and invented servers. The tests with real servers cover only the database engine.
- **Clusters of Redis and Valkey:** Yorozu shows the keys of the connected server, not the keys of the complete cluster.
- **Path in the address:** Yorozu uses only the host and the port of a search engine. A reverse proxy with a path, such as `/search`, does not work.
- **Clusters of MongoDB and Neo4j:** Nobody has tested a sharded cluster of MongoDB or a cluster of Neo4j.
- **Sign-in to MongoDB:** Yorozu does not support X.509 certificates, AWS, OIDC, and Kerberos.
- **`mongosh`:** The editor accepts the listed operations of a collection and a database, not JavaScript. Variables, functions, and loops do not work.
- **Redis commands without an end:** The editor refuses `SUBSCRIBE` and `MONITOR`, because the answers never end. Use `redis-cli` for both.

### Scope

- **Not included:** Yorozu has no diagrams of the tables, no backups, and no management of database users.
- **Earlier versions:** Yorozu 2026.12.31-3 and earlier versions cannot read the connections to MongoDB, Neo4j, and Redis. Yorozu 2026.12.31-4 and earlier versions cannot read the connections to Elasticsearch and OpenSearch.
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
