# Use Yorozu

The guide is for people who installed Yorozu. For the installation, read the [README](../README.md#install).

- [Connect to a database](#connect-to-a-database)
- [Protect a connection](#protect-a-connection)
- [Find tables and other names](#find-tables-and-other-names)
- [Keyboard shortcuts](#keyboard-shortcuts)

## Connect to a database

### Add a connection

1. Press <kbd>⌘N</kbd>.
2. Paste the URL of the server into **Paste a URL**, or fill in the fields.
3. Click **Test the connection**.
4. Click **Save**.

| Field | Content |
| --- | --- |
| **Paste a URL** | An address such as `postgres://user@host:5432/database`. Yorozu copies the parts to the other fields, and then empties the field, because a URL can contain a password. |
| **Database** | The product. **MySQL** also works for MariaDB, **Redis** for Valkey, and **Elasticsearch** for OpenSearch. |
| **Name** | The name in the sidebar. Without a name, Yorozu uses the database and the host. |
| Color buttons | The color that marks the connection in the window: **Blue**, **Teal**, **Green**, **Gold**, **Rose**, or **Slate**. |
| **Host** and **Port** | The address of the server. An empty host means `127.0.0.1`, and an empty port means the default port of the product. |
| **User** | The name for the sign-in. SQL databases need a user. |
| **Database name** | The database that Yorozu opens first. Redis has a **Database number** instead, such as `0`. |
| **Options** | Options of a MongoDB address, such as `replicaSet=rs0&authSource=admin`. |
| **Password** | The [source of the password](#select-the-source-of-the-password). |
| **Encryption** | The [encryption](#encrypt-a-connection) of the connection. |
| **SSH tunnel** | A host of `~/.ssh/config`, or `user@host`. |
| **Arguments of ssh** | More options for the tunnel, such as `-p 2222`. |
| **Startup SQL** | SQL that runs after each connection, such as `SET TIME ZONE 'UTC'`. Only SQL databases have the field. |
| **Protection** | The [protection](#protect-a-connection) against accidental changes. |

- **Accepted URLs:** Yorozu reads the addresses of all supported databases, also with the prefix `jdbc:`. Examples are `mysql://`, `sqlserver://`, `mongodb+srv://`, `rediss://`, `neo4j+s://`, and `https://`.
- **Path in a URL:** Yorozu uses only the host and the port of a web address. A reverse proxy with a path, such as `/search`, does not work.
- **MongoDB with a DNS list:** For an address with `mongodb+srv://`, Yorozu selects **Read the servers of the cluster from the DNS**. The connection then has no port.
- **Neo4j:** Yorozu uses the HTTP port, which is 7474, or 7473 with encryption. In a `bolt://` or `neo4j://` address, Yorozu replaces the port 7687.
- **SSH tunnel:** Yorozu uses the program `ssh` of macOS. The tunnel cannot ask a question, so `ssh` must sign in without a password or a passphrase.
- **Time limit:** Yorozu stops an attempt if the server does not answer within 10 seconds.

### Open a SQLite file

- Drop the file on the window or on the icon in the Dock.
- Press <kbd>⌘O</kbd>, and select the file.

Yorozu adds a connection for the file. If the sidebar already contains the file, Yorozu opens the existing connection.

### Select the source of the password

| Source | Effect |
| --- | --- |
| **Keep in the Keychain** | macOS stores the password in the Keychain. |
| **Ask each time** | Yorozu asks for the password at each connection, and does not store the password. |
| **Run a command** | Yorozu runs a command, such as `aws rds generate-db-auth-token --hostname …`. The complete output is the password. |
| **No password** | Yorozu signs in without a password. |

- **API key:** For Elasticsearch and OpenSearch, the field is **Password or API key**. For an API key, leave the user empty.
- **Repeated command:** Yorozu runs the command again only after the server rejects the password.
- **Time limit:** The command has 120 seconds.
- **Secrets in the command:** Do not write a password into the command, because Yorozu stores the command as readable text.

### Encrypt a connection

| Choice | Effect |
| --- | --- |
| **Check the certificate** | Yorozu encrypts the connection and checks the identity of the server. The choice is the default for a new connection. |
| **Encrypt only** | Yorozu encrypts the connection. Another computer can pretend to be the server, because Yorozu does not check the certificate. |
| **Off** | The network can read the password and the data. |

To trust your own certificate authority, select the file of the certificate below **Check the certificate**. Without a file, Yorozu uses the certificates of macOS.

> [!WARNING]
> Redis, Valkey, Neo4j, Elasticsearch, and OpenSearch receive your password or your API key as readable text if the encryption is off. Turn on the encryption, or use an SSH tunnel, unless the server runs on your Mac.

### Use and change connections

| Goal | Action |
| --- | --- |
| Connect | Click the connection in the sidebar. A green dot marks an open connection. |
| End a connection, or stop an attempt | Right-click the connection, and select **Disconnect**. |
| Open an editor for a connection | Right-click the connection, and select **New SQL editor** or **New console**. |
| Change the settings | Right-click the connection, and select **Edit…**. |
| Copy the settings | Right-click the connection, and select **Duplicate**. The copy does not contain the password. |
| Delete a connection | Right-click the connection, select **Delete…**, and click **Delete**. |

- **Effect of a deletion:** Yorozu forgets the settings and the password. The database does not change.
- **Tabs after a disconnection:** Yorozu closes the tabs with tables, documents, and keys of the connection. Editors and comparisons stay open.
- **Password of an existing connection:** To keep the password, leave the field empty.
- **Unfinished work:** Yorozu asks a question before you lose changes, for example if you close a tab or quit the app.

## Protect a connection

A protected connection starts read-only.

- **Purpose:** The protection prevents mistakes, and does not replace the permissions of the database. For production, also use a database user that can only read.

To protect a connection, select **Reject statements that change data** in its settings. For databases without SQL, the name is **Reject commands that change data**.

A lock in the sidebar and a colored line at the top of the window mark a protected connection.

### Allow changes for 15 minutes

1. Click **Protected** in the title bar.
2. Enter the name of the connection.
3. Click **Allow changes for 15 min**.

- **Remaining time:** The title bar shows **Changes allowed for … min**. The time also passes while the Mac sleeps.
- **Early end:** To protect the connection again, click **Changes allowed for … min**.
- **Other places:** The review sheet, the import sheet, and the editors offer the same dialog with **Allow changes…**.

### Differences between the products

| Product | Method of the protection |
| --- | --- |
| MySQL, MariaDB, PostgreSQL, and SQLite | Yorozu refuses statements that can change data. The sessions of the database are also read-only. |
| SQL Server | SQL Server has no read-only transactions. Yorozu rejects a change by the text of the statement, and rolls back a change that Yorozu did not recognize. |
| MongoDB | MongoDB has no read-only sessions. Yorozu sends only commands from a list of reading commands. |
| Neo4j | Yorozu sends statements in read-only transactions. |
| Redis and Valkey | The servers have no read-only mode. Yorozu uses the list of commands that the server reports, and refuses unknown commands and scripts. |
| Elasticsearch and OpenSearch | The servers have no read-only sessions. Yorozu sends only requests from a list of reading requests, and SQL that starts with `SELECT`, `SHOW`, `DESCRIBE`, or `EXPLAIN`. |

In a protected SQL connection, Yorozu also refuses `COMMIT` and the other statements that control a transaction.

## Find tables and other names

### Use the sidebar

| Goal | Action |
| --- | --- |
| Open a table, a collection, an index, a label, or a database with keys | Click the name. |
| Filter the names | Press <kbd>⌥⌘F</kbd>, and type a part of the name. <kbd>Return</kbd> selects the first match. |
| See the definition of a function | Click the function. The definition opens in an editor. |
| See the definition of a table or a view | Open the table, and select [**Structure**](#see-the-structure-of-a-table). |
| Copy a name | Right-click the name, and select **Copy name**. |
| Hide or show the sidebar | Press <kbd>⌥⌘S</kbd>. |

- **Numbers:** The number beside a name is the estimated number of rows or documents.
- **Schemas:** The sidebar shows schemas only if the database has more than one schema of users. Schemas of the system are at the end.
- **Later tables:** Yorozu reads the names when you connect. To see a table that appeared later, disconnect, and connect again.
- **Many schemas:** At first, Yorozu reads only the first 20 schemas. Yorozu reads another schema when you open the schema.
- **Groups of a search engine:** The groups are **Indexes**, **Aliases**, **Data streams**, and **System**. **System** is closed at first.

### Search for everything

1. Press <kbd>⌘K</kbd>, or click **Search** in the title bar.
2. Type words of the name.
3. Press <kbd>Return</kbd>.

- **Content:** The list contains the names of all open connections, the connections, all commands of the app, and the 20 newest statements of the history.
- **Words:** A word can be a part of the name, of the schema, or of the connection.
- **Length:** The list shows up to 100 rows.

## Keyboard shortcuts

The menus show the same functions. <kbd>⌘K</kbd> lists all commands, tables, and connections.

### Window and tabs

| Shortcut | Action |
| --- | --- |
| <kbd>⌘K</kbd> | Find a command, a table, or a connection |
| <kbd>⌘N</kbd> | Add a connection |
| <kbd>⌘O</kbd> | Open a SQLite file |
| <kbd>⌘T</kbd> | Open an editor |
| <kbd>⇧⌘D</kbd> | Open a comparison |
| <kbd>⌘W</kbd> | Close the tab |
| <kbd>⇧⌘W</kbd> | Close the window |
| <kbd>⌃Tab</kbd>, <kbd>⌃⇧Tab</kbd> | Show the next or the previous tab |
| <kbd>⌘1</kbd> to <kbd>⌘6</kbd> | Show a tab by its position |
| <kbd>⌘F</kbd> | Go to the search field or the filter of the tab |
| <kbd>⌥⌘F</kbd> | Filter the connections |
| <kbd>⌥⌘S</kbd> | Show or hide the sidebar |
| <kbd>⌥⌘I</kbd> | Show or hide the details of the selected row |
| <kbd>⌘R</kbd> | Read the content again |
| <kbd>⌘Y</kbd> | Show the history |
| <kbd>⌘+</kbd>, <kbd>⌘-</kbd>, <kbd>⌘0</kbd> | Larger text, smaller text, original size |
| <kbd>⌘,</kbd> | Open the settings |
