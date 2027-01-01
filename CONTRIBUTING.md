# Contribute to Yorozu

The document is for Rust developers who want to change Yorozu.

- **Language:** Yorozu is a native macOS app, written in Rust.
- **User interface:** [GPUI](https://gpui.rs) draws the window on the GPU.
- **Databases:** The app contains the client of each database. No other program is necessary, except for `ssh` and the password commands of the user.

[Development](docs/development.md) describes all checks, the tests with real servers, the measurements, and the images.

## Build from source

You need [rustup](https://rustup.rs) and the Xcode Command Line Tools. `rust-toolchain.toml` selects the Rust version.

| Task | Command |
| --- | --- |
| Run the app | `cargo run --release` |
| Build `target/bundle/Yorozu.app` | `script/bundle` |
| Run the tests | `cargo test --workspace` |
| Run the linter | `cargo clippy --workspace --all-targets --all-features -- -D warnings` |
| Check the documentation of the code | `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps` |
| Format the code | `cargo fmt --all` |
| Render the images of the documentation | `cargo run -p yorozu --example screenshots -- docs/images` |

- **Approval:** A build on your own Mac needs no approval.
- **Missing tools:** If the build fails with `xcrun: error: invalid active developer path`, run `xcode-select --install`.

## Source code

The workspace has five crates:

| Crate | Content | Rule |
| --- | --- | --- |
| `crates/yorozu_sql` | Reads SQL text: statements, dangers, secrets, completion, and format | No connection |
| `crates/yorozu_core` | The database engine: connections, structure, commands, edits, comparison, and files | No `unsafe` code, and no dependency on GPUI |
| `crates/yorozu_macos` | All calls to the frameworks of macOS | All `unsafe` code of the app, and no dependency on GPUI |
| `crates/yorozu` | The app: window, tabs, dialogs, menus, and settings | Calls to a server only in a background thread |
| `crates/webpki_roots` | An empty replacement for a dependency with a license that Yorozu does not accept | No content |

The engine separates the relational databases from the other databases:

```mermaid
flowchart LR
    window["yorozu/src/ui"]
    window --> connection["Connection and Session"]
    window --> store["DataStore"]
    connection --> link["link.rs"]
    link --> sql["MySQL, PostgreSQL, SQLite, SQL Server"]
    store --> documents["Documents"]
    store --> keys["Keys"]
    store --> console["Console"]
    documents --> mongo["MongoDB"]
    documents --> neo4j["Neo4j"]
    documents --> search["Elasticsearch and OpenSearch"]
    documents --> dynamodb["DynamoDB"]
    documents --> cassandra["Cassandra"]
    keys --> redis["Redis and Valkey"]
    console --> mongo
    console --> neo4j
    console --> search
    console --> dynamodb
    console --> cassandra
    console --> redis
```

An edit follows the same path in all databases:

```mermaid
flowchart TD
    edit["The user edits a value"] --> pending["The tab adds the edit to the list"]
    pending --> plan["The engine creates the commands from the list"]
    plan --> review["The sheet shows the edits and the commands"]
    review --> permit{"Does the connection allow changes?"}
    permit -- No --> ask["The user types the name of the connection"]
    ask --> apply
    permit -- Yes --> apply["The server runs the commands with the old values as a condition"]
    apply --> same{"Do the old values still match?"}
    same -- Yes --> undo["Yorozu offers to undo the edits"]
    same -- No --> conflict["Yorozu shows the difference"]
```

### Files

| Path | Content |
| --- | --- |
| `yorozu_sql/src/classify.rs` | Decides whether a statement changes data |
| `yorozu_sql/src/danger.rs` | Finds statements that can remove or change much more than the user wants |
| `yorozu_sql/src/secret.rs` | Hides the passwords of a statement before the app stores the statement |
| `yorozu_core/src/script.rs` | Decides which statements run, and whether a protected connection refuses them |
| `yorozu_core/src/link.rs` | Separates the relational databases from the rest of the engine |
| `yorozu_core/src/worker.rs` | Owns the connection of a session, and stops changes in a protected connection |
| `yorozu_core/src/changes.rs` | Collects the edits of a table |
| `yorozu_core/src/changes/apply.rs` | Applies the edits, and finds the statements that revert them |
| `yorozu_core/src/compare.rs` | Compares two results and the definitions of two tables |
| `yorozu_core/src/store.rs` | The interface of the databases without SQL: `Backend`, `Documents`, `Keys`, and `Console` |
| `yorozu_core/src/store/mongo` | MongoDB |
| `yorozu_core/src/store/neo4j` | Neo4j, with the HTTP interface of the server |
| `yorozu_core/src/store/redis` | Redis and Valkey |
| `yorozu_core/src/store/search` | Elasticsearch and OpenSearch |
| `yorozu_core/src/store/dynamodb` | DynamoDB, with its HTTP interface and the signature of the requests |
| `yorozu_core/src/store/cassandra` | Cassandra, with the driver `scylla` |
| `yorozu_core/src/data.rs` | The values of the databases without SQL |
| `yorozu_core/src/http.rs` | Sends requests with HTTP/1.1 through the tunnel and the encryption of a connection |
| `yorozu/src/secrets.rs` | Separates the window from the Keychain. The tests replace the Keychain. |
| `yorozu/src/store.rs` | Reads and writes the files of the app |
| `yorozu/src/actions.rs` | Lists the commands, the keyboard shortcuts, and the menus |
| `yorozu/src/ui/repeats.rs` | Ends the repetitions of a key, and keeps the keys of an open menu away from the rows |
| `yorozu/src/ui/table` | The rows and the structure of a table |
| `yorozu/src/ui/sql` | The editor for SQL |
| `yorozu/src/ui/documents` | The documents of a collection, the items of DynamoDB, the rows of Cassandra, and the nodes and relationships of a graph |
| `yorozu/src/ui/keys` | The keys of a key-value database |
| `yorozu/src/ui/console` | The editor for the commands of the databases without SQL |
| `yorozu/src/ui/graph` | The diagram of nodes and relationships |
| `yorozu/src/ui/changes` | The sheet with the edits of the databases without SQL |
| `yorozu/examples/screenshots` | Draws the images, with invented servers that the tests of the window also use |
| `script/bundle` | Creates and signs the app bundle |
| `script/third-party-licenses` | Collects the licenses of the dependencies for the app bundle |
| `.github/workflows/ci.yml` | Checks each pull request and each commit on `develop` |
| `.github/workflows/servers.yml` | Runs the tests with real servers on Linux |
| `.github/workflows/build.yml` | Tests a commit, and builds the app bundle for `nightly.yml` and `release.yml` |
| `.github/workflows/nightly.yml` | Replaces the nightly build |
| `.github/workflows/release.yml` | Publishes a release |

The paths of the crates start in the folder `crates`.

### Rules for a change

- **Protection first:** If a check cannot recognize a command, the check must treat the command as a change.
- **No silent write:** Show the commands of an edit before they run. Tell the user if Yorozu cannot undo an operation.
- **Old values as a condition:** Each edit contains the values that the user saw, so the edit never overwrites the change of another user.
- **One transaction:** Apply a list of edits completely or not at all. If the server has no transactions, tell the user how many edits the server applied.
- **Unknown result:** If the connection ends during a change, tell the user that the server can have applied the change. Never repeat the change automatically.
- **No secrets in files:** Never write a password to a file, to the log, or into an error message.
- **No blocked window:** Call the functions of `yorozu_core` that wait for a server only in a background thread.
- **A next step in each error:** Describe the cause in plain words, and tell the user what to do.
- **Invented data in tests and images:** Never add real names, servers, or data to the repository.
- **A reason for each `unsafe` block:** Describe in a `SAFETY` comment why the call is correct.

## Components and dependencies

- **Components:** Build the window with the components of [GPUI Kit](https://gpui-kit.com). Create an own element only if GPUI Kit has no component with the function, and describe the reason in a comment.
- **Versions:** Keep each crate at its latest version. The command `cargo update --dry-run --verbose` lists the crates with a newer version.
- **Older versions:** If another crate needs an older version, write the reason above the entry in `Cargo.toml`.
- **Unused crates:** Remove each crate and each feature that the code does not use.

## Sign the app with your own certificate

By default, `script/bundle` creates an ad hoc signature, so macOS cannot recognize two builds as the same app.
Each build can need the access to the Keychain again.

A certificate from your own keychain gives your builds the same identity on your own Mac:

1. Open **Keychain Access**, and select **Keychain Access** > **Certificate Assistant** > **Create a Certificate**.
2. Enter a name, such as `Yorozu Development`.
3. Select the identity type **Self Signed Root**.
4. Select the certificate type **Code Signing**.
5. Run the script with the name of the certificate:

   ```sh
   CODESIGN_IDENTITY="Yorozu Development" script/bundle
   ```

> [!CAUTION]
> Never add a certificate or its private key to the repository.

## Branches

| Branch | Content | Effect of each new commit |
| --- | --- | --- |
| `develop` | The latest state. `develop` is the default branch. | A workflow replaces the prerelease `nightly`. |
| `main` | The released state | A workflow publishes a release with a new tag. |

To submit a change:

1. Create a branch from `develop`.
2. Write the commit messages in the format of [Conventional Commits](https://www.conventionalcommits.org).
3. Open a pull request to `develop`.
4. After the check succeeds, merge the pull request with **Squash and merge** or **Rebase and merge**.

## Publish a release

1. Open a pull request from `develop` to `main`:

   ```sh
   gh pr create --base main --head develop --title "Release" --body ""
   ```

2. After the check succeeds, merge the pull request with **Create a merge commit**.

The release workflow then tests the commit, builds the app, and creates the tag and the release.

- **Format of the tag:** `vYYYY.MM.DD-N`, for example `v2026.12.28-1`
- **Date:** The date in Japan at the start of the workflow
- **Number:** `N` counts the releases of the date and starts at 1.

| Situation | Action |
| --- | --- |
| You want to build the same commit again. | Run `gh workflow run release.yml --ref main`. The release gets the next number. |
| You want to update the cask before the daily update of the [Homebrew tap](https://github.com/seijikohara/homebrew-tap). | Run `gh workflow run update.yml --repo seijikohara/homebrew-tap`. |
| The release workflow fails. | Correct the cause, and run the workflow again. A failed workflow publishes no release. |
| The nightly workflow fails. | Correct the cause, and run the workflow again. The previous nightly build stays available. |

## Protected branches and tags

[Rulesets](https://github.com/seijikohara/yorozu/rules) protect the branches and the release tags.
The rules apply to everyone, including administrators.

| Ruleset | Target | Rules |
| --- | --- | --- |
| `develop` | `develop` | No deletion and no force push. A change needs a pull request, a successful check, and a linear history. |
| `main` | `main` | No deletion and no force push. A change needs a pull request, a successful check, and a merge commit. |
| `release tags` | `v*` | Nobody can move or delete a tag. |

The tag `nightly` has no protection, because each nightly build moves the tag.

## Write the documents

The [document standard](https://github.com/seijikohara/homebrew-tap/blob/main/docs/document-standard.md) applies to all apps of the Homebrew tap.
The most important rules:

- **Sentences:** Write one fact in each sentence, in the active voice, with at most 25 words.
- **Nouns:** Repeat the noun instead of a demonstrative such as `this` or `those`.
- **Facts:** State measured values and conditions. Do not state an opinion or a guess.
- **Form:** Prefer a list or a table to a long explanation.
- **README:** Describe what the app does for its user. Technical elements belong in `CONTRIBUTING.md`.
