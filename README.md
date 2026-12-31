<div align="center">

<img src="docs/images/icon.png" alt="" width="112">

# Yorozu

**A database client that shows your edits as SQL before it applies them**

[![CI](https://github.com/seijikohara/yorozu/actions/workflows/ci.yml/badge.svg?branch=develop)](https://github.com/seijikohara/yorozu/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/seijikohara/yorozu?label=release)](https://github.com/seijikohara/yorozu/releases/latest)
[![License](https://img.shields.io/github/license/seijikohara/yorozu)](LICENSE)

[Install](#install) | [First steps](#first-steps) | [Contribute](CONTRIBUTING.md)

</div>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/review-dark.png">
  <img src="docs/images/review-light.png" alt="A sheet with three changes in the table order_items. It lists the old and the new values, and shows the SQL that applies the changes.">
</picture>

Yorozu is a client for MySQL, MariaDB, PostgreSQL, SQLite, and SQL Server, for Macs with Apple silicon.
It is a native app, written in Rust. [GPUI](https://gpui.rs) draws the window on the GPU.
The Japanese word *yorozu* means "all kinds of things".

- **Review before you write:** Yorozu collects your edits of a table. It shows the SQL that applies them and the SQL that undoes them. One transaction then applies all edits or none.
- **Protected connections:** A protected connection starts read-only. To change data, you type the name of the connection, and Yorozu allows changes for 15 minutes.
- **Comparison:** Compare the rows of two tables or two SQL results, also from different connections. Yorozu marks each value that differs.
- **Relations:** Follow a foreign key in both directions. A trail above the rows shows your path and leads back.
- **SQL editor:** Run statements with completion, several results, transactions, plans, and a searchable history.
- **Files:** Export rows as CSV, TSV, JSON, Markdown, or `INSERT` statements. Import CSV and TSV files after a check of all values.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/table-dark.png">
  <img src="docs/images/table-light.png" alt="The rows of the table order_items, with an updated, a deleted, and a new row. A trail above the rows leads from customers to orders and order_items.">
</picture>

## Install

You need a Mac with Apple silicon and macOS 14 or later.
Yorozu does not support Macs with an Intel processor.
Development and tests use macOS 26 on an Apple M2 Pro. Earlier versions are untested.

### Install with Homebrew

1. Run this command:

   ```sh
   brew install --cask seijikohara/tap/yorozu
   ```

2. [Approve the app](#approve-the-app).

To update the app, run `brew upgrade --cask yorozu`.
The cask contains a new release within one day.

To remove the app, run `brew uninstall --cask yorozu`.

For the nightly build, use the cask `seijikohara/tap/yorozu@nightly` instead.
It contains the latest commit of the `develop` branch.
A nightly build has no version for Homebrew, so `brew upgrade` skips it unless you name the cask.
You can install only one of the two casks.

### Install without Homebrew

1. Download one of these builds:

   | Build | Content | Download |
   | --- | --- | --- |
   | Release | The latest release, from the `main` branch | [`Yorozu-arm64.zip`](https://github.com/seijikohara/yorozu/releases/latest/download/Yorozu-arm64.zip) |
   | Nightly | The latest commit of the `develop` branch | [`Yorozu-nightly-arm64.zip`](https://github.com/seijikohara/yorozu/releases/download/nightly/Yorozu-nightly-arm64.zip) |

2. Open the archive, and move **Yorozu** to the **Applications** folder.
3. [Approve the app](#approve-the-app).

To update the app, repeat these steps. Yorozu does not update itself.

### Change from Relata

Relata is the earlier name of Yorozu.

1. Quit Relata.
2. Install Yorozu:
   - **With Homebrew:** Run `brew update`, and then `brew upgrade --cask yorozu`. Homebrew replaces the cask `relata`.
   - **With Homebrew, nightly build:** Run `brew update`, and then `brew upgrade --cask yorozu@nightly`. Homebrew replaces the cask `relata@nightly`.
   - **Without Homebrew:** Download Yorozu, and move **Relata** to the Trash.
3. [Approve the app](#approve-the-app).

Yorozu takes over the data of Relata:

- **Connections, history, and settings:** Yorozu copies them at its first start. The old files stay in `~/Library/Application Support/Relata/`.
- **Passwords:** At the first connection, macOS asks whether Yorozu can read the password of Relata. Select **Allow**.

### Approve the app

Apple has not notarized Yorozu, so macOS blocks the first start.
Notarization needs a paid Apple Developer account, which this project does not have.
Approve the app only if you trust this repository:

1. Open **Yorozu**. In the warning, select **Done**, not **Move to Trash**.
2. Open **System Settings**, and select **Privacy & Security**.
3. Scroll down to **Security**, and select **Open Anyway** next to the message about Yorozu. The button disappears about one hour after step 1.
4. Enter your login password.

macOS asks again after each update, because it cannot recognize two builds as the same app.
[Apple describes these steps](https://support.apple.com/en-us/102445) in more detail.

### Verify the download

GitHub signs a record of the origin of each build.
To make sure that this repository produced your download, run this command before you open the archive:

```sh
gh attestation verify Yorozu-arm64.zip --repo seijikohara/yorozu
```

For the nightly build, use the name of its archive.
If the command reports an error, delete the archive and download it again.

## First steps

| Goal | Action |
| --- | --- |
| Open a SQLite file | Drop the file on the window, or press <kbd>⌘O</kbd> |
| Add a connection to a server | Press <kbd>⌘N</kbd> |
| Protect a connection | Select **Reject statements that change data** in its settings |
| Open a table | Click it in the sidebar, or press <kbd>⌘K</kbd> and type its name |
| Follow a foreign key | <kbd>⌘</kbd>-click the value |
| Edit a value | Double-click the cell, and press <kbd>Return</kbd> to accept the new value |
| Edit a value with several lines | Double-click the cell, and press <kbd>⌘Return</kbd> in the row details to accept the new value |
| Review and apply your edits | Press <kbd>⌘S</kbd> |
| Write SQL | Press <kbd>⌘T</kbd> |
| Compare two tables | Press <kbd>⇧⌘D</kbd> |

The menus list the other functions with their keyboard shortcuts.
To find a table, a connection, or a command by its name, press <kbd>⌘K</kbd>.

## Supported databases

The tests of the database engine ran on these versions:

| Database | Supported versions | Tested versions |
| --- | --- | --- |
| MySQL | 5.7 or later | 5.7.31, 8.4.7, and 26.10.0 |
| MariaDB | No fixed minimum | 11.4.5 |
| PostgreSQL | 12 or later | 12.10 and 19.0 |
| SQLite | 3 | The version in the app |
| SQL Server | 2016 or later | Not tested with a server |

Amazon Aurora uses the protocols of MySQL and PostgreSQL. Nobody has tested Yorozu with Aurora.

## Privacy

Yorozu contains no account, no telemetry, and no search for updates.
It opens network connections only to your databases and SSH servers.

- **Passwords:** The macOS Keychain stores them. The files, the history, and the log of Yorozu do not contain the passwords that you enter in the password field.
- **Connections:** `~/Library/Application Support/Yorozu/` contains the addresses, the user names, the startup SQL, and the password commands.
- **History:** The same folder contains the last 1,000 statements from the SQL editors. Yorozu replaces a password after words such as `IDENTIFIED BY`, `PASSWORD`, and `SECRET` with `<hidden>`. All other values stay in the statement, for example a password in the values of an `INSERT`.
- **Open editors:** The same folder contains the text of the open SQL editors, including the passwords in that text.
- **Settings:** The user defaults of macOS contain the settings of the app and the position of the window.
- **Links:** The link **Yorozu on GitHub** opens your browser.

## Performance

| Measurement | Value |
| --- | --- |
| Memory with an open SQLite database | 28 MB |
| CPU time in 10 minutes without use | 0.01 seconds |
| Size of the app | 36 MB |

The values come from a release build on December 31, 2026. These conditions apply:

- **Mac:** Apple M2 Pro with 32 GB of memory and macOS 26.7.5.
- **Memory:** The physical footprint that the command `footprint` reports.
- **Database:** Two tables with 12,000 rows in total. The display slept during the measurement.

## Limits

- **SQL Server and Aurora:** Nobody has tested Yorozu with these servers. The tests for SQL Server cover only the parts that need no server.
- **Window and servers:** The tests of the window use only SQLite. The tests with MySQL, MariaDB, and PostgreSQL cover only the database engine.
- **Protection:** A protected connection prevents mistakes, and does not replace the permissions of the database. For production, also use a database user that can only read.
- **Protection with SQL Server:** SQL Server has no read-only transactions. Yorozu rejects a change by the text of the statement, and rolls back a change that it did not recognize.
- **Tables without a key:** You cannot edit a table that has no primary key and no unique index without `NULL`.
- **Undo:** Yorozu offers to undo applied edits only for some seconds. It cannot restore rows that the database changed because of a deletion.
- **Statements in the SQL editor:** Yorozu runs them directly. It does not collect them for a review, and cannot undo them.
- **Large imports:** Yorozu writes a file with more than 1,000 rows directly, in one transaction. You cannot undo the import.
- **Comparison:** Yorozu compares up to 100,000 rows of each side.
- **Results:** An SQL result pauses after 1,000 rows by default. You can load more rows, or change the limit.
- **Review:** The sheet shows the first 300 changes. It applies all of them.
- **Colors in SQL:** The editor does not color some words, such as `AS` and `AND`.
- **Other databases:** Yorozu does not support MongoDB, Redis, or Oracle Database.
- **Not included:** Yorozu has no diagrams of the tables, no backups, and no management of database users.
- **Languages:** The app is available only in English.

## Prior art

| Project | Idea |
| --- | --- |
| [DbGate](https://github.com/dbgate/dbgate) | Edits of a table become a script that the user reads first, and foreign keys lead to other tables |
| [DBeaver](https://github.com/dbeaver/dbeaver) | One client for many kinds of databases |

Yorozu is an independent project. It contains no code from these products.

## License

Yorozu uses the [MIT license](LICENSE).
The app bundle contains the licenses of all dependencies in `Contents/Resources/ThirdPartyLicenses.txt`.
