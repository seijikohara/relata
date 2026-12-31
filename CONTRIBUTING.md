# Contribute to Yorozu

This document is for Rust developers who want to change Yorozu.

## Build from source

You need [rustup](https://rustup.rs) and the Xcode Command Line Tools.
`rust-toolchain.toml` selects the Rust version.

| Task | Command |
| --- | --- |
| Run the app | `cargo run --release` |
| Build `target/bundle/Yorozu.app` | `script/bundle` |
| Run the tests | `cargo test --workspace` |
| Format the code | `cargo fmt --all` |

A build on your own Mac needs no approval.
If the build fails with `xcrun: error: invalid active developer path`, run `xcode-select --install`.

[Development](docs/development.md) lists all checks of the CI.
It also describes the tests with real servers, the measurements, and the images.

## Source code

| Path | Content |
| --- | --- |
| `crates/yorozu_sql` | Reads SQL text: statements, dangers, secrets, completion, and format. It opens no connection. |
| `crates/yorozu_core` | The database engine: connections, structure, statements, edits, comparison, and files. It does not depend on GPUI. |
| `crates/yorozu_macos` | All calls to the frameworks of macOS, and all `unsafe` code of the app. It does not depend on GPUI. |
| `crates/yorozu` | The app: window, tabs, dialogs, menus, and settings |
| `crates/webpki_roots` | An empty replacement for a dependency with a license that Yorozu does not accept |
| `script/bundle` | Creates and signs the app bundle |
| `script/third-party-licenses` | Collects the licenses of the dependencies for the app bundle |
| `.github/workflows/ci.yml` | Checks each pull request and each commit on `develop` |
| `.github/workflows/build.yml` | Tests a commit and builds the app bundle for the next two workflows |
| `.github/workflows/nightly.yml` | Replaces the nightly build |
| `.github/workflows/release.yml` | Publishes a release |

These modules contain the most important decisions:

| Module | Content |
| --- | --- |
| `yorozu_sql/src/classify.rs` | Decides whether a statement changes data |
| `yorozu_sql/src/danger.rs` | Finds statements that can remove or change much more than the user wants |
| `yorozu_sql/src/secret.rs` | Hides the passwords of a statement before the app stores it |
| `yorozu_core/src/script.rs` | Decides which statements run, and whether a protected connection refuses them |
| `yorozu_core/src/link.rs` | Separates the databases from the rest of the engine |
| `yorozu_core/src/worker.rs` | Owns the connection of a session, and stops changes in a protected connection |
| `yorozu_core/src/changes.rs` | Collects the edits of a table |
| `yorozu_core/src/changes/apply.rs` | Applies the edits, and finds the statements that revert them |
| `yorozu_core/src/compare.rs` | Compares two results and the definitions of two tables |
| `yorozu/src/secrets.rs` | Separates the window from the Keychain, so the tests can replace the Keychain |
| `yorozu/src/store.rs` | Reads and writes the files of the app |
| `yorozu/src/actions.rs` | Lists the commands, the keyboard shortcuts, and the menus |
| `yorozu/src/ui` | Draws the window |

### Rules for a change

- **Protection first:** If the check cannot recognize a statement, it must treat the statement as a change.
- **No silent write:** Show the SQL of an edit before it runs. Tell the user if Yorozu cannot undo an operation.
- **One transaction:** Apply the edits of a table completely, or not at all.
- **No secrets in files:** Never write a password to a file, to the log, or into an error message.
- **No blocked window:** Call the functions of `yorozu_core` that wait for a server only in a background thread.
- **A next step in each error:** Describe the cause in plain words, and tell the user what to do.
- **Invented data in tests and images:** Never add real names, servers, or data to the repository.
- **A reason for each `unsafe` block:** Describe in a `SAFETY` comment why the call is correct.

## Sign the app with your own certificate

`script/bundle` creates an ad hoc signature by default.
macOS then cannot recognize a new build as the same app, so each build can ask for the access to the Keychain again.
A certificate from your own keychain solves this problem on your own Mac:

1. Open **Keychain Access**, and select **Keychain Access** > **Certificate Assistant** > **Create a Certificate**.
2. Enter a name, such as `Yorozu Development`.
3. Select the identity type **Self Signed Root** and the certificate type **Code Signing**.
4. Run the script with the name of the certificate:

   ```sh
   CODESIGN_IDENTITY="Yorozu Development" script/bundle
   ```

Never add a certificate or its private key to the repository.

## Branches

| Branch | Content | A new commit publishes |
| --- | --- | --- |
| `develop` | The latest state. This is the default branch. | The prerelease `nightly`, which replaces the previous one |
| `main` | The released state | A release with a new tag |

To submit a change:

1. Create a branch from `develop`.
2. Use [Conventional Commits](https://www.conventionalcommits.org) for the commit messages.
3. Open a pull request to `develop`.
4. Merge the pull request with **Squash and merge** or **Rebase and merge** after the check succeeds.

## Publish a release

1. Open a pull request from `develop` to `main`:

   ```sh
   gh pr create --base main --head develop --title "Release" --body ""
   ```

2. Merge the pull request with **Create a merge commit** after the check succeeds.

The release workflow then tests the commit, builds the app, and creates the tag and the release.
The tag has the format `vYYYY.MM.DD-N`, for example `v2026.12.28-1`.
The date is the date in Japan. `N` counts the releases of that day and starts at 1.

To build the same commit again, run `gh workflow run release.yml --ref main`.
The new release gets the next number.

The [Homebrew tap](https://github.com/seijikohara/homebrew-tap) looks for a new release once a day.
To update the cask immediately, run `gh workflow run update.yml --repo seijikohara/homebrew-tap`.

If the release workflow fails, no release appears. Correct the cause, and run the workflow again.
If the nightly workflow fails, the previous nightly build stays available.

## Protected branches and tags

[Rulesets](https://github.com/seijikohara/yorozu/rules) protect the branches and the release tags.
They apply to everyone, including administrators.

| Ruleset | Target | Rules |
| --- | --- | --- |
| `develop` | `develop` | No deletion and no force push. Changes need a pull request, a successful check, and a linear history. |
| `main` | `main` | No deletion and no force push. Changes need a pull request, a successful check, and a merge commit. |
| `release tags` | `v*` | A tag cannot move, and nobody can delete it. |

The tag `nightly` has no protection, because it moves with each nightly build.
