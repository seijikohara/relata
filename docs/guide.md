# Use Yorozu

The guide is for people who installed Yorozu. For the installation, read the [README](../README.md#install).

- [Connect to a database](#connect-to-a-database)
- [Protect a connection](#protect-a-connection)
- [Find tables and other names](#find-tables-and-other-names)
- [Work with the rows of a table](#work-with-the-rows-of-a-table)
- [Edit, review, and apply changes](#edit-review-and-apply-changes)
- [Write SQL](#write-sql)
- [Compare two tables](#compare-two-tables)
- [Exchange rows with files](#exchange-rows-with-files)
- [Work with documents](#work-with-documents)
- [Explore a graph](#explore-a-graph)
- [Edit keys](#edit-keys)
- [Write commands for other databases](#write-commands-for-other-databases)
- [Change the settings](#change-the-settings)
- [What Yorozu stores](#what-yorozu-stores)
- [Solve a problem](#solve-a-problem)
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
| **Host** and **Port** | The address of the server. An empty host means `127.0.0.1`, and an empty port means the default port of the product. For DynamoDB, the region selects the host. |
| **User** | The name for the sign-in. SQL databases need a user. DynamoDB has an **Access key ID** instead. |
| **Database name** | The database that Yorozu opens first. Redis has a **Database number** instead, such as `0`. Cassandra has a **Keyspace**, and DynamoDB has a **Region**. |
| **Options** | Options of a MongoDB address, such as `replicaSet=rs0&authSource=admin`. |
| **Password** | The [source of the password](#select-the-source-of-the-password). DynamoDB has a **Secret access key** instead. |
| **Encryption** | The [encryption](#encrypt-a-connection) of the connection. |
| **SSH tunnel** | A host of `~/.ssh/config`, or `user@host`. |
| **Arguments of ssh** | More options for the tunnel, such as `-p 2222`. |
| **Startup SQL** | SQL that runs after each connection, such as `SET TIME ZONE 'UTC'`. Only SQL databases have the field. |
| **Protection** | The [protection](#protect-a-connection) against accidental changes. |

- **Accepted URLs:** Yorozu reads the addresses of all supported databases, also with the prefix `jdbc:`. Examples are `mysql://`, `sqlserver://`, `mongodb+srv://`, `rediss://`, `neo4j+s://`, `cassandra://`, and `https://`.
- **Path in a URL:** Yorozu uses only the host and the port of a web address. A reverse proxy with a path, such as `/search`, does not work.
- **MongoDB with a DNS list:** For an address with `mongodb+srv://`, Yorozu selects **Read the servers of the cluster from the DNS**. The connection then has no port.
- **Neo4j:** Yorozu uses the HTTP port, which is 7474, or 7473 with encryption. In a `bolt://` or `neo4j://` address, Yorozu replaces the port 7687.
- **Cassandra:** Enter one server of the cluster. Yorozu sends all requests to the server, and the server asks the other ones.
- **SSH tunnel:** Yorozu uses the program `ssh` of macOS. The tunnel cannot ask a question, so `ssh` must sign in without a password or a passphrase.
- **Time limit:** Yorozu stops an attempt if the server does not answer within 10 seconds.

### Connect to DynamoDB

1. Select **DynamoDB** under **Database**.
2. Enter the **Region**, such as `ap-northeast-1`. Leave **Host** empty, unless you use another endpoint.
3. Enter the **Access key ID** and the **Secret access key**.

For a temporary key, a command supplies all parts of the key:

1. Leave **Access key ID** empty.
2. Under **Secret access key**, select **Run a command**.
3. Enter `aws configure export-credentials --profile <name>`.

- **Output of the command:** Yorozu reads the JSON with `AccessKeyId`, `SecretAccessKey`, and `SessionToken`. Another command can print only the secret access key.
- **End of a temporary key:** Yorozu runs the command again after the server rejects the key.
- **Files of AWS:** Yorozu does not read the folder `~/.aws`. Only the command reads the folder.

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
- **DynamoDB:** The command can also print a [temporary key](#connect-to-dynamodb) as JSON.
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
> Redis, Valkey, Neo4j, Cassandra, Elasticsearch, and OpenSearch receive your password or your API key as readable text if the encryption is off. Turn on the encryption, or use an SSH tunnel, unless the server runs on your Mac.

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
- **End of the app:** The window closes at once. Yorozu then ends the connections, and quits within a few seconds.
- **Start during the end:** If you open Yorozu or a file in the meantime, Yorozu starts again. Open the file again after the start.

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
| DynamoDB | The service has no read-only sessions. Yorozu sends only operations from a list of reading operations, and PartiQL that starts with `SELECT`. |
| Cassandra | The servers have no read-only sessions. Yorozu sends only statements that start with `SELECT`, `DESCRIBE`, or `LIST`. |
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
- **Later tables:** Yorozu reads the names when you connect, and again after a statement or a command that can change a name. To see a table that another user created, right-click the connection, and select **Read the names again**.
- **Open transactions:** If a transaction in an SQL editor changed the structure, Yorozu reads the names only after the end of the transaction.
- **Many schemas:** At first, Yorozu reads only the first 20 schemas. Yorozu reads another schema when you open the schema.
- **Groups of a search engine:** The groups are **Indexes**, **Aliases**, **Data streams**, and **System**. **System** is closed at first.
- **DynamoDB:** The secondary indexes of a table stand below the table. Amazon updates the number of items about every six hours. From the 201st table, the sidebar shows no number and no indexes.
- **Cassandra:** The sidebar shows the keyspaces like schemas. Cassandra supplies no number of rows.

### Search for everything

1. Press <kbd>⌘K</kbd>, or click **Search** in the title bar.
2. Type words of the name.
3. Press <kbd>Return</kbd>.

- **Content:** The list contains the names of all open connections, the connections, all commands of the app, and the 20 newest statements of the history.
- **Words:** A word can be a part of the name, of the schema, or of the connection.
- **Length:** The list shows up to 100 rows.

## Work with the rows of a table

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/table-dark.png">
  <img src="images/table-light.png" alt="The rows of the table order_items, with an updated, a deleted, and a new row. A trail above the rows leads from customers to orders and order_items.">
</picture>

- **More rows:** Scroll to the end to read the next page. A page has 500 rows by default.
- **Number of rows:** The number beside the name of the table is an estimate. To count the rows, click **Count all rows** at the bottom.
- **Long values:** A cell shows up to 200 characters. The panel with the details shows up to 20,000 characters, and a copy contains the complete value.
- **Binary values:** A cell shows the number of bytes, and the panel shows hexadecimal numbers.

### Filter and sort the rows

| Goal | Action |
| --- | --- |
| Add a condition | Press <kbd>⌘F</kbd>, select the column and the operator, enter the value, and press <kbd>Return</kbd>. |
| Find the rows with the value of a cell | Right-click the cell, and select **Filter by this value**. |
| Change a condition | Click the condition. |
| Remove one condition or all conditions | Click the cross in the condition, or click **Clear**. |
| Write a condition in SQL | Click **SQL**, type a condition such as `total > 100 AND note IS NULL`, and press <kbd>Return</kbd>. |
| Sort by a column | Click the arrows in the header. The order changes from descending to ascending, and then to no order. |
| Sort by more columns | <kbd>⇧</kbd>-click the arrows in the other headers. |

- **Combination:** A row must meet all conditions.
- **Operators:** The operators are **is**, **is not**, **<**, **<=**, **>**, **>=**, **contains**, **starts with**, **ends with**, **is NULL**, and **is not NULL**.

### Follow a foreign key

A key marks the columns of the primary key, and a link marks the columns with a foreign key.

| Goal | Action |
| --- | --- |
| Go to the referenced row | <kbd>⌘</kbd>-click the value, click the arrow in the cell, or press <kbd>⌘↓</kbd>. |
| Go back | Press <kbd>⌘↑</kbd>, or click an earlier table in the trail above the rows. |
| Find the rows that refer to a row | Select the row, and look at **Referenced by** in the panel. Click a table to see the rows. |

### See all values of a row

To show or hide the panel with the details, press <kbd>⌥⌘I</kbd>. The panel shows the complete value of the selected cell, and below **Row** the values of all columns.

- **JSON:** The panel arranges JSON in lines.
- **Copy:** To copy the value, click **Copy the value**.

### Select and copy cells

| Goal | Action |
| --- | --- |
| Select a range | Drag over the cells, or hold <kbd>⇧</kbd> and press the arrow keys. |
| Select all rows | Press <kbd>⌘A</kbd>. |
| Copy the selected cells | Press <kbd>⌘C</kbd>. Tabs separate the values. |
| Copy the cells in another format | Right-click the selection, and select **Copy as CSV**, **Copy as JSON**, **Copy as Markdown**, or **Copy as INSERT**. |

### See the structure of a table

Select **Structure** above the rows.

- **Lists:** The page lists the columns, the indexes, the foreign keys in both directions, and the triggers.
- **Definition:** **Definition** contains the SQL that creates the table.

## Edit, review, and apply changes

Yorozu collects your changes, and sends nothing to the database before your review.

### Change rows

| Goal | Action |
| --- | --- |
| Edit a value | Double-click the cell, or press <kbd>Return</kbd>. To accept the new value, press <kbd>Return</kbd> again. |
| Edit a value with several lines | Double-click the cell. The text opens in the panel. To accept the new value, press <kbd>⌘Return</kbd>, or click **Done**. |
| Accept a value, and edit the next column | Press <kbd>Tab</kbd>. For the previous column, press <kbd>⇧Tab</kbd>. |
| Close the field without a change | Press <kbd>Esc</kbd>. |
| Set a value to `NULL` | Press <kbd>⌥⌘⌫</kbd>. |
| Add a row | Press <kbd>⇧⌘N</kbd>. A cell with **default** gets its value from the database. |
| Duplicate the selected rows | Press <kbd>⌘D</kbd>. |
| Delete the selected rows | Press <kbd>⌘⌫</kbd>. To keep the rows, press <kbd>⌘⌫</kbd> again. |
| Undo or redo a change | Press <kbd>⌘Z</kbd> or <kbd>⇧⌘Z</kbd>. |
| Discard all changes | Click **Discard** in the bar with the changes. <kbd>⌘Z</kbd> returns the changes. |

- **Filter and new rows:** A new row gets the values of your conditions with **is**, except for the columns of the key.
- **Tables without a key:** You cannot edit a table that has no primary key and no unique index without `NULL`, because Yorozu cannot identify a row.
- **Views:** A view is read-only, because a view has no rows of its own. Edit the rows of its tables.
- **Generated columns:** You cannot change a column whose values the database calculates. SQL Server also does not change an identity column.

### Review and apply the changes

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/review-dark.png">
  <img src="images/review-light.png" alt="A sheet with three edits of the table order_items. The left side lists the old and the new values, and the right side shows the SQL that applies the edits.">
</picture>

1. Press <kbd>⌘S</kbd>, or click **Review…** in the bar with the changes.
2. Compare the old and the new values.
3. Read the commands. In a table, **To undo** shows the commands that restore the earlier state.
4. Click **Apply … changes**.

- **Length:** The sheet shows the first 300 changes, and applies all of them.
- **SQL databases:** The database applies all changes in one transaction, or none.
- **SQLite tables with a rule such as `ON CONFLICT REPLACE`:** The rule deletes another row with the same value. Yorozu does not use the rule, so the database refuses the change or the import. SQLite then also ignores `OR REPLACE` and `OR IGNORE` in the triggers of the table.
- **MongoDB without a replica set:** A single server has no transactions. If an edit fails, the earlier edits of the sheet stay, and Yorozu shows how many edits the server applied.
- **Cassandra, Elasticsearch, and OpenSearch:** The servers have no transaction for several edits. If an edit fails, the earlier edits of the sheet stay, and Yorozu shows how many edits the server applied.
- **DynamoDB:** One transaction contains up to 100 changes or 4 MB. Yorozu divides a longer list into several transactions. If one transaction fails, the earlier ones stay.
- **Stop:** To stop during the work, click **Stop**.

### Solve a conflict with another user

Each command contains the values that you saw. If another user changed a value in the meantime, the server refuses the change.

- **Changed value:** The sheet shows **The database has … now.** or **The server has … now.** below the change.
- **Deleted row:** The sheet shows **The database does not have this row any more.** or **The server does not have it any more.**
- **Other failures:** The message of the server is above the changes. **The server refused the change.** marks the change that caused the failure, if the server names it.
- **Next step:** Close the sheet, press <kbd>⌘R</kbd> to read the rows again, and correct your changes.

### Undo applied changes

After the success, a message offers **Undo…** for 8 seconds. The button opens a sheet with the commands that restore the earlier state.

- **Missing offer:** The message has no button if the server cannot restore the earlier state exactly.
- **Rows of other tables:** A foreign key can delete or change rows of other tables after a deletion or after a new key. Yorozu cannot restore the rows, except after `ON UPDATE CASCADE`. Before you apply the changes, the sheet warns you, and names the tables that refer to the changed rows.
- **MySQL `TIMESTAMP` values:** At the end of the daylight saving time, one hour occurs twice. After the undo of a deletion, a time in the hour can be one hour earlier or later.
- **MySQL rows with the number 0:** MySQL creates a new number for 0 in an auto-increment column. After the deletion or the insertion of a row with the number 0, the message has no button.
- **Part of the changes:** If the server applied only a part, the sheet offers **Undo … changes…** for the part.

### Handle an interrupted answer

If the connection ends, or if you click **Stop**, while the server applies changes, Yorozu sometimes does not know the result. The sheet then says that the server possibly has the changes, or can have performed a part of them.

1. Close the sheet.
2. Press <kbd>⌘R</kbd>, and check the data.
3. Apply the remaining changes again, or discard the changes.

For documents and graphs, Yorozu compares the list with the server after the next reading. The message **The server already has … changes** reports the changes that Yorozu removed from the list.

## Write SQL

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/sql-dark.png">
  <img src="images/sql-light.png" alt="An editor with two SQL statements, and the rows of the first statement below the editor">
</picture>

Press <kbd>⌘T</kbd> to open an editor. The button above the text selects the connection.

| Goal | Action |
| --- | --- |
| Run the statement at the cursor | Press <kbd>⌘Return</kbd>. A line at the left marks the statement. |
| Run a part of the text | Select the part, and press <kbd>⌘Return</kbd>. |
| Run all statements | Press <kbd>⇧⌘Return</kbd>. |
| Stop the running statement | Press <kbd>⌘.</kbd>. |
| See how the server runs a statement | Press <kbd>⌥⌘E</kbd>. The statement does not run. |
| Format the statements | Press <kbd>⇧⌘F</kbd>. With a selection, Yorozu formats only the selection. |
| Complete a name | Type, or press <kbd>⌃Space</kbd>. |
| Make a line a comment | Press <kbd>⌘/</kbd>. |
| Search in the text | Press <kbd>⌘F</kbd>. |
| Write the rows of a result to a file | Press <kbd>⇧⌘E</kbd>. |

- **No review:** Yorozu runs a statement directly. You see no review, and you cannot undo the statement.
- **Order:** The statements run one after the other. An error stops the rest.
- **Separate sessions:** Each editor has its own session. A transaction or a setting in one tab has no effect on the other tabs.
- **Plans:** In a protected connection to MySQL or MariaDB, you cannot see the plan of a change. The servers need the permission for the change.
- **Colors:** The editor does not color some words, such as `AS` and `AND`.

### Read the results

- **Several results:** Each result has a tab. **Messages** lists the statements without rows, the notices of the server, and the errors.
- **Errors:** To go to the error in the text, click the button with the line and the column.
- **More rows:** A result pauses after 1,000 rows by default. To continue, click **Load 1,000 more**. You can change the number in the [settings](#change-the-settings).
- **Export:** An export contains all rows of the result. If the result paused, Yorozu runs the statement again.

### Answer the question before a dangerous statement

Yorozu asks a question before a statement that can change or delete many rows:

- `UPDATE` or `DELETE` without a condition, or with a condition that is always true
- `DROP`, also of a column or a partition
- `TRUNCATE`

To continue, click **Run anyway**. To change the text, click **Cancel**.

### Use a transaction

Start a transaction with the statement of your database, such as `BEGIN`. The label **Transaction open** appears above the editor.

| Goal | Action |
| --- | --- |
| Save the changes | Click **Commit**. |
| Discard the changes | Click **Roll back**. |

If you close the tab during a transaction, the server discards the changes. Yorozu asks a question first.

### Find an earlier command

1. Press <kbd>⌘Y</kbd>, or click **History** in the title bar.
2. Type a part of the text, and select the command.

Yorozu opens the command in an editor, and does not run the command. The history contains the last 1,000 commands of all editors.

- **Passwords:** Yorozu replaces a password after words such as `IDENTIFIED BY`, `PASSWORD`, and `AUTH` with `<hidden>`.
- **Repeated commands:** A repeated command replaces the earlier entry.
- **Long commands:** The history does not contain commands with more than 64 KiB.

## Compare two tables

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/compare-dark.png">
  <img src="images/compare-light.png" alt="A comparison of the table products in two databases. The list contains three changed rows, two rows of the first database, and one row of the second database.">
</picture>

1. Press <kbd>⇧⌘D</kbd>.
2. Select the connection and the table of each side. For the result of a statement, select **SQL**.
3. Click **Compare**, or press <kbd>⌘Return</kbd>.
4. If the key is wrong, select the columns that identify a row under **Key**.

- **Start:** The table or the editor of the open tab becomes the left side.
- **Key:** At first, Yorozu uses the primary key of a table, or the first column that both sides have.
- **Rows:** The list shows only rows that differ. To limit the list, select **Changed** or **Only in …**. In a changed cell, the value of the left side is above the value of the right side.
- **Structure:** **Structure** compares the columns, the primary key, the indexes, and the foreign keys of two tables.
- **Columns of one side:** Yorozu does not compare a column that only one side has. The line **Not compared** lists the columns.
- **Export:** <kbd>⇧⌘E</kbd> writes the visible differences to a file, with a column for each side.
- **Limits:** Yorozu compares up to 100,000 rows of each side, and compares only SQL databases. A statement must return rows, and must not change data.

## Exchange rows with files

### Export rows

1. Press <kbd>⇧⌘E</kbd>.
2. Select the format.
3. Click **Choose a file…**, and select the place.

| Format | Content |
| --- | --- |
| **CSV** | Commas separate the values. `NULL` is nothing between two commas, and an empty text is `""`. |
| **TSV** | Tabs separate the values. `NULL` is nothing between two tabs, and an empty text is `""`. |
| **JSON** | An array with an object for each row |
| **Markdown** | A table for a document or a pull request |
| **INSERT** | SQL statements that add the rows to a table |

An export of a table contains all rows that meet your conditions, and not only the rows on the screen.

### Import a CSV or TSV file

1. Click **Import…** above the rows, and select the file.
2. Check **Delimiter** and **Encoding**. If the first line has no names, turn off **The first line has names**.
3. Select the column of the table for each column of the file. **Not imported** leaves out a column.
4. Read the result of the check. If Yorozu finds problems, correct the file or the columns.
5. Click **Add … to the changes** or **Import …**.

- **Small files:** Yorozu adds up to 1,000 rows to your changes. The database gets the rows after your [review](#review-and-apply-the-changes).
- **Large files:** Yorozu writes a file with more than 1,000 rows directly, in one transaction. You cannot undo the import.
- **Delimiters:** Comma, tab, semicolon, and vertical bar
- **Encodings:** UTF-8, UTF-16 LE, UTF-16 BE, and Shift_JIS
- **Names:** Yorozu connects columns with the same name. Capital letters, spaces, hyphens, and underscores make no difference.
- **Missing values:** An empty field becomes `NULL`. If the column does not accept `NULL`, the column gets its default value, or an empty text.
- **Problems:** The sheet lists the first 100 problems with the line and the column. The database can still refuse a row, for example because of a duplicate key.

## Work with documents

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/documents-dark.png">
  <img src="images/documents-light.png" alt="The documents of the collection orders as a table. The panel on the right shows the selected document as a tree.">
</picture>

To open a collection, an index, an alias, or a data stream, click the name in the sidebar. The table and the changes work as described in [Work with the rows of a table](#work-with-the-rows-of-a-table) and [Edit, review, and apply changes](#edit-review-and-apply-changes).

The items of DynamoDB and the rows of Cassandra work like documents. The buttons and the messages then say "item" or "row".

### Filter documents

Type a condition in the field above the table, and press <kbd>Return</kbd>.

| Database | Syntax | Example |
| --- | --- | --- |
| MongoDB | Query of MongoDB | `{price: {$gt: 20}}` |
| Elasticsearch and OpenSearch | Lucene | `status:open AND total:>100` |
| Elasticsearch and OpenSearch | Query in JSON | `{"term": {"status": "open"}}` |
| DynamoDB | Condition of PartiQL | `"customer" = 'a-42' AND "total" > 100` |
| Cassandra | Condition of CQL | `customer = 'a-42' AND placed_at > '2027-01-01'` |

- **Order:** Type the fields in the second field, such as `name, created desc`. You can also click the arrows in the header.
- **Order of DynamoDB and Cassandra:** DynamoDB orders only by the keys of the table or the index. Cassandra orders only by the clustering columns, and needs a condition for the partition key.
- **Value of a cell:** Right-click the cell, and select **Filter by this value**.
- **Columns:** The table shows up to 200 fields. The panel shows all fields of the selected document.

### Edit documents

| Goal | Action |
| --- | --- |
| Edit one value | Double-click the cell. |
| Edit the complete document | Click **Edit** in the panel, change the text, and press <kbd>⌘Return</kbd>. |
| Add a document | Press <kbd>⇧⌘N</kbd>. |
| Set a value to `null` | Press <kbd>⌥⌘⌫</kbd>. |
| Duplicate or delete the selected documents | Press <kbd>⌘D</kbd> or <kbd>⌘⌫</kbd>. |
| See the fields, the indexes, and the options or the settings | Select **Structure**. |
| Write the documents to a file | Press <kbd>⇧⌘E</kbd>. Yorozu writes JSON, NDJSON, or CSV. |

- **Long values:** A value with several lines or with more than 1,000 bytes opens the text of the document.
- **Numbers of MongoDB:** To keep the type of each number in a JSON or NDJSON file, turn on **Keep the types of the numbers**.

### Limits of MongoDB

- **Views and time series:** The documents of a view or a time series are read-only, because MongoDB does not change single documents of either.

### Limits of DynamoDB

> [!IMPORTANT]
> Amazon bills each reading. **Count all items**, and an export without a condition, read the complete table.

- **Pages:** Without a condition, Yorozu reads only one page when you open a table.
- **Conditions:** A condition with `=` or `IN` for the partition key reads only the items with the key. Another condition can read the complete table.
- **Key:** You cannot change the key of an item. Add an item with the new key, and delete the old item.
- **Deletions:** Before a deletion, Yorozu reads the items again. Yorozu refuses to delete an item with an attribute that you did not see. The reading needs the permission `dynamodb:BatchGetItem`.
- **Short gap before a deletion:** If another program adds an attribute between the reading and the deletion, DynamoDB deletes the attribute too. A condition of DynamoDB cannot name an unknown attribute.
- **Indexes:** The items of a secondary index are read-only. Change the items in the table.
- **Sets and binary values:** Yorozu writes the values as `StringSet(["a"])`, `NumberSet([1, 2])`, and `Binary("AAEC")`. A binary value has the form Base64.
- **Large items:** DynamoDB stores up to 400 KB in an item, with the names of the attributes.
- **Many attributes:** In the table, you cannot delete an item with more than about 150 attributes, because one request cannot compare all of them. The message contains a statement for a console.

### Limits of Cassandra

- **Primary key:** You cannot change the primary key of a row. Add a row with the new key, and delete the old row.
- **Read-only rows:** You cannot edit a materialized view, a virtual table, a table of the system, and a table with a column of the type `counter`.
- **Lightweight transactions:** Each edit compares the old values with a lightweight transaction. The servers need more time for the edit than for a normal write.
- **Static columns:** The value of a static column changes for all rows with the same partition key. The review sheet names the column.
- **Static columns of a new row:** Add the row without the value, and change the column afterwards. A copy of a row contains no static values.
- **Two statements for one edit:** An edit of a static column and another column of the same row needs two statements. If only the first statement succeeds, the sheet offers **Undo … changes…** for the part.
- **Other columns in a condition:** The server can require `ALLOW FILTERING` at the end of the condition. The server can then read the complete table.
- **Order of several partitions:** Remove the order if the condition contains `IN` for the partition key. Cassandra cannot divide the sorted rows of several partitions into pages.
- **Time to live:** Each value that you write gets the default time to live of the table. An undo does not restore the earlier time to live of a value.
- **Consistency:** Yorozu reads and writes with the consistency `LOCAL_QUORUM`.

### Limits of Elasticsearch and OpenSearch

- **Address of a document:** You cannot edit `_index`, `_id`, and `_routing`, because the three fields identify the document.
- **Incomplete documents:** Yorozu refuses to edit a document if the index does not store the complete `_source`. The edit would delete the missing fields.
- **Hidden fields:** Yorozu cannot detect fields that the permissions of a search engine hide from you. An edit of the document deletes the hidden fields.
- **Data streams:** You cannot undo the deletion of a document from an earlier index of the stream, because only the newest index accepts new documents. The limit applies to all indexes while a rollover waits for the next document.
- **Indexes of a data stream:** If you open an index of a data stream directly or through an alias, you cannot undo a deletion. The server accepts new documents only through the stream.
- **Delay of a search:** The servers find a changed document only after the refresh interval of the index. Yorozu refreshes the index after your edits from the sheet.
- **Long lists of OpenSearch:** Before version 3.3, a list ends after 10,000 documents, because the server has no unique order for more documents.
- **Order by a text field:** A search engine cannot order the documents by a field of the type `text`, unless the field has a `keyword` form or `fielddata`.

## Explore a graph

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/graph-dark.png">
  <img src="images/graph-light.png" alt="A diagram with a customer, products, and categories. The panel on the right shows the properties of the selected node.">
</picture>

Neo4j stores a graph. In the sidebar, click a label to see its nodes, or click a type to see its relationships.

### Use the diagram

| Goal | Action |
| --- | --- |
| See a node with the neighbors as a diagram | Right-click the node in the table, and select **Show in graph**. |
| See a result of Cypher as a diagram | Return nodes and relationships, for example `MATCH p = (a)-[]->(b) RETURN p LIMIT 50`. |
| See the properties of a node or a relationship | Click the node or the name of the relationship. |
| Add the neighbors of a node to the diagram | Select the node, and click **Expand**. |
| Move a node or the picture | Drag the node or the background. |
| Change the zoom | Pinch on the trackpad, or hold <kbd>⌘</kbd> and scroll. |
| See the complete picture | Click **Fit**. |
| Select the next node | Press an arrow key. |

- **Size:** A diagram shows up to 500 nodes and 2,000 relationships. The view **Elements** lists all of them in a table.
- **Expand:** One step adds up to 50 relationships.

### Edit nodes and relationships

| Goal | Action |
| --- | --- |
| Filter the nodes or the relationships | Type a condition of Cypher, such as `n.total > 100` for nodes or `r.total > 100` for relationships. |
| Edit a property | Double-click the cell. |
| Remove a property | Press <kbd>⌥⌘⌫</kbd>. |
| Add a node | Click **New node**, and write the properties. |
| Add a relationship | Click **New relationship**, and enter the `elementId` of both nodes in **From** and **To**. |

- **Labels:** You cannot edit the labels of a node in the table. Use `SET` and `REMOVE` in a console.
- **Ends of a relationship:** A relationship keeps its two nodes. Add another relationship, and delete the old one.
- **Identifier:** Neo4j assigns the `elementId`, so you cannot change the identifier.
- **Version:** Edits of nodes and relationships need Neo4j 5.26 or later.

## Edit keys

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/keys-dark.png">
  <img src="images/keys-light.png" alt="A list of keys with their types, expiries, and sizes. The right side shows the fields of the selected hash.">
</picture>

To see the keys of Redis or Valkey, click the number of the database in the sidebar.

### Find keys

| Goal | Action |
| --- | --- |
| Find keys by name | Type a pattern in the field above the list, for example `session:*`, and press <kbd>Return</kbd>. |
| Find keys by type | Click **All types**, and select a type. |
| See the keys as a tree | Select **Tree**. The colons of the names separate the levels. |
| Read the next keys | Click **Read more**. |
| Select several keys | Hold <kbd>⇧</kbd> or <kbd>⌘</kbd>, and click the keys. <kbd>⌘A</kbd> selects all keys of the list. |
| Write the selected keys to a file | Press <kbd>⇧⌘E</kbd>. Yorozu writes JSON. Without a selection, the file contains all keys of the list. |

- **Part of the keys:** The line below the list shows how many keys the server examined. **No key meets the conditions yet** means that the server did not examine all keys.
- **Clusters:** Yorozu shows the keys of the connected server, not the keys of the complete cluster.

### Change a key

| Goal | Action |
| --- | --- |
| Add a key | Click **New key**. You can select the type and the time until the server deletes the key. |
| Rename a key | Click the pencil beside the name. |
| Change the expiry of a key | Click the expiry of the open key, and enter a time such as `1 h 30 min`. |
| Edit an element of a hash, a list, a set, or a sorted set | Double-click the cell. |
| Edit a text or a JSON document | Click the pencil above the value, change the text, and press <kbd>⌘Return</kbd>. |
| Add an element | Press <kbd>⇧⌘N</kbd>. |
| Delete the selected keys or elements | Press <kbd>⌘⌫</kbd>. |
| Save a value to a file | Click the button for the download above the value. |

Your changes wait for the [review](#review-and-apply-the-changes), as the changes of a table do.

- **Form of the value:** Select **Auto**, **Text**, **JSON**, or **Hex** above the value.
- **Bytes:** In a field, write a byte as `\xff` and a backslash as `\\`. In a field with one line, write a line break as `\n` and a tab as `\t`.
- **Streams:** You can add and delete entries of a stream. The server cannot change an entry.
- **Large values:** You can edit up to 1,000 bytes in a cell, and up to 1 MiB in the panel. For a larger value, use the [editor for commands](#write-commands-for-other-databases).
- **Long times:** A key can stay for 36,500 days at most.
- **Fields with an expiry:** The value of a hash field keeps its expiry after a new value and after a new name.
- **Groups:** If you delete a group of the tree, Yorozu deletes only the keys that the list contains.

## Write commands for other databases

For a database without SQL, <kbd>⌘T</kbd> opens a console. Click an example in the empty console to copy the text into the editor.

| Database | Syntax | Example |
| --- | --- | --- |
| MongoDB | Commands of `mongosh` | `db.orders.find({status: "open"})` |
| Neo4j | Cypher, with a semicolon between two statements | `MATCH (n) RETURN n LIMIT 25` |
| DynamoDB | PartiQL, or the name of an operation with JSON | `DescribeTable {"TableName": "orders"}` |
| Cassandra | CQL, with a semicolon between two statements | `SELECT * FROM shop.orders LIMIT 25;` |
| Redis and Valkey | One command in each line | `HGETALL user:1` |
| Elasticsearch and OpenSearch | A method and a path. The JSON of a request starts on the next line. | `GET /_cat/indices` |

The buttons and the shortcuts are the same as in the [SQL editor](#write-sql).

- **Missing functions:** A console cannot format the text. Redis, DynamoDB, and Cassandra have no plans.
- **Database:** The button beside the connection selects the database or the keyspace for the commands. A search engine and DynamoDB have no button for the database.
- **Number of results:** **Limit** sets the largest number of documents, items, or rows in a result. The SQL editors use the same number.
- **Dangerous commands:** Yorozu asks a question before a command that removes or replaces much data, such as `FLUSHALL`, `dropDatabase`, `DeleteTable`, or the `DELETE` of an index.
- **No review:** Yorozu runs a command directly. You see no review, and you cannot undo the command.

### Read the results of a command

| View | Content |
| --- | --- |
| **Graph** | The [diagram](#use-the-diagram) of the nodes and the relationships |
| **Elements** | A row for each node and each relationship |
| **Tree** | The parts of the values. <kbd>⌘C</kbd> copies the selected part, and <kbd>⌥⌘C</kbd> copies its path. |
| **Table** | A row for each document or row. The table shows up to 200 columns, and an export contains all columns. |
| **Text** | The text with its line breaks |

Yorozu offers only the views that fit the result. To write a result to a file, press <kbd>⇧⌘E</kbd>.

### Commands of MongoDB

Yorozu accepts the operations in the table. Yorozu runs no JavaScript, so variables, functions, and loops do not work.

| Target | Operations |
| --- | --- |
| Collection, reading | `find`, `findOne`, `aggregate`, `countDocuments`, `estimatedDocumentCount`, `distinct`, `getIndexes`, and `stats` |
| Collection, writing | `insertOne`, `insertMany`, `updateOne`, `updateMany`, `replaceOne`, `deleteOne`, `deleteMany`, `bulkWrite`, `findOneAndUpdate`, `findOneAndReplace`, and `findOneAndDelete` |
| Collection, structure | `createIndex`, `createIndexes`, `dropIndex`, `drop`, and `renameCollection` |
| Database | `runCommand`, `adminCommand`, `createCollection`, `dropDatabase`, `getCollectionNames`, `getCollectionInfos`, `stats`, `serverStatus`, `version`, `currentOp`, and `killOp` |
| Server | `show dbs` and `show collections` |

To name another database, write `db.getSiblingDB("name")`. For a collection with other characters in the name, write `db.getCollection("name")`.

### Commands of DynamoDB

- **PartiQL:** Write a semicolon between two statements. An example is `SELECT * FROM "orders" WHERE "id" = '42'`.
- **Operations:** Write the name of an operation of the DynamoDB API, and the body as JSON. Operations without a body need only the name, such as `ListTables`.
- **Price:** Yorozu shows the read units that the command used.
- **Placeholders:** Write the value in place of `?`. For a binary value, use `ExecuteStatement` with the field `Parameters`.
- **Protected connections:** Yorozu refuses `SearchVectors`, `GetResourcePolicy`, `ExecuteTransaction`, and `BatchExecuteStatement`, also for a reading.

### Commands of Cassandra

- **Keyspace:** Select the keyspace with the button above the text, or write the keyspace before the table. The editor refuses `USE`.
- **Commands of `cqlsh`:** The editor refuses commands that belong to `cqlsh`, such as `COPY` and `CONSISTENCY`. `DESCRIBE` works, because the server knows the statement.
- **Batches:** The text from `BEGIN BATCH` to `APPLY BATCH` is one statement.
- **Comments:** A comment starts with `--` or `//`, or stands between `/*` and `*/`.
- **Large results:** A result stops after 64 MB.
- **Order of several partitions:** A statement with `IN` for the partition key and `ORDER BY` needs a `LIMIT` of up to 5,000 rows.
- **Long names:** If the name of a keyspace has more than 48 characters, write the keyspace before the table.

### Commands of Redis and Valkey

- **Transactions:** Select all lines from `MULTI` to `EXEC`, and press <kbd>⌘Return</kbd>.
- **Comments:** A line that starts with `#` is a comment.
- **Commands without an end:** The editor refuses `SUBSCRIBE` and `MONITOR`, because the answers never end. Use `redis-cli` for both.
- **Database:** The editor refuses `SELECT`. Select the database with the button above the text.
- **Sign-in:** The editor refuses `AUTH`. Change the user in the settings of the connection.

## Change the settings

Press <kbd>⌘,</kbd> to open the settings. Each change has an effect at once.

| Page | Setting | Values | Default |
| --- | --- | --- | --- |
| **Tables** | **Rows per page of a table** | 200, 500, or 1,000 | 500 |
| **SQL** | **Rows of an SQL result** | 200, 1,000, 5,000, or 10,000 | 1,000 |
| **SQL** | **Uppercase keywords** | On or off | On |
| **Appearance** | **Text size** | 12, 13, 14, 15, 16, 17, 18, 20, or 22 | 16 |

- **SQL history:** To remove all commands from the history, click **Clear…** on the page **SQL**.
- **Uppercase keywords:** The command **Format** writes `SELECT` instead of `select`.
- **Text size:** <kbd>⌘+</kbd>, <kbd>⌘-</kbd>, and <kbd>⌘0</kbd> change the text size of the app.
- **Colors:** Yorozu follows the appearance of macOS, which you change in **System Settings**.
- **Language:** The app is available only in English.

## What Yorozu stores

| Content | Location |
| --- | --- |
| The connections: names, colors, addresses, user names, IDs of access keys, startup SQL, and password commands | `~/Library/Application Support/Yorozu/connections.json` |
| The last 1,000 commands from the editors | `~/Library/Application Support/Yorozu/history.json` |
| The texts of the open editors, including the passwords in the text | `~/Library/Application Support/Yorozu/editors.json` |
| The passwords, the API keys, and the secret access keys | The macOS Keychain, with the service `io.github.seijikohara.yorozu` |
| The settings and the position of the window | `~/Library/Preferences/io.github.seijikohara.yorozu.plist` |
| The process ID of the running app. Yorozu locks the file, and therefore runs only once. | `io.github.seijikohara.yorozu.lock` in the temporary folder of your account (`$TMPDIR`) |

- **Access:** Only your account can read the three files in the folder `Yorozu`.
- **Open editors:** Yorozu opens the texts again at the next start.
- **Values in the history:** Yorozu hides passwords after known words. All other values stay in the command, for example a password in the values of an `INSERT`.
- **History of requests:** In a request to a search engine, Yorozu also hides the values of fields such as `password` and `api_key`.
- **History of DynamoDB:** Yorozu changes a command with the name `SecretAccessKey` or `SessionToken` before the history gets the command:
  - `<hidden>` replaces the values, and the names of other attributes.
  - The table stays after `FROM`, `INTO`, or `UPDATE`, and in `TableName`.
  - The options of the API stay with their contents, such as `IndexName` and `Limit`.
  - The comments disappear.
  - If the command has a mistake, or an operation that Yorozu does not know, `<hidden>` replaces the complete command.
- **Addresses in the history:** Yorozu also hides the password in an address such as `https://user:password@host`, except in a command for Redis or Valkey.
- **Damaged file:** If Yorozu cannot read a file, Yorozu renames the file to a name such as `connections-damaged-20270101-120000.json`.

### Delete the stored data

| Content | Action |
| --- | --- |
| A connection with its password | Right-click the connection, select **Delete…**, and click **Delete**. |
| The history | Open the settings, select **SQL**, and click **Clear…**. |
| The text of an editor | Close the tab. |
| All files | Delete the connections, quit Yorozu, and delete the folder `~/Library/Application Support/Yorozu`. |

## Solve a problem

| Problem or message | Solution |
| --- | --- |
| **Cannot connect to …** | Check the host and the port. If the server is in another network, add an SSH tunnel. |
| **The server did not answer within 10 seconds.** | Check the network, a firewall, and the address. |
| **The server rejected the sign-in: …** | Check the user and the password in the settings of the connection. |
| **The temporary access key ended at …** | Sign in to AWS again, for example with `aws sso login`. Then connect again. |
| **… Check the date and the time of your Mac.** | DynamoDB rejects a request with a wrong time. Turn on the automatic time in **System Settings**. |
| **Yorozu needs Apache Cassandra 4.0 or later. …** | Update the server. |
| **… add ALLOW FILTERING to the end of the condition. …** | Use a condition for the partition key. To read the complete table, add `ALLOW FILTERING`. |
| **The server asks for the password as plain text. …** | Select **Check the certificate** in the settings of the connection. |
| **Cannot encrypt the connection: …** | Select the file of your certificate authority below **Check the certificate**. |
| **The SSH tunnel failed: …** | Run `ssh` with the same host in a terminal. Load your key into the agent, because the tunnel cannot ask for a passphrase. |
| **The command for the sign-in failed: …** | Run the command in a terminal to see the details. |
| **The startup SQL failed: …** | Correct **Startup SQL** in the settings of the connection. |
| **This connection is protected. …** | [Allow changes](#allow-changes-for-15-minutes) for 15 minutes. |
| **The rows are read-only** | Read the reason in the message. A table needs a primary key or a unique index without `NULL`. |
| **The column … does not accept NULL.** | Enter a value. |
| **The database has … now.** | [Another user changed the value](#solve-a-conflict-with-another-user). Read the rows again. |
| **The server possibly has the changes. …** | Close the sheet, and [check the data](#handle-an-interrupted-answer). |
| **The connection to the server was lost, and Yorozu connected again. …** | Set the settings of the session again, for example with `USE` or `SET`, and run the statement again. |
| **The result is closed. …** | Run the statement again to read more rows. |
| **The … result has more than one row with the key …** | Select more columns under **Key**, so that the key identifies each row. |
| **You have no permission to read the key** | The administrator of the server can add the permission to your user. |
| **Yorozu cannot read all connections** | Read the name of the file in the message. The file contains the connections that Yorozu could not read. |
| **Yorozu cannot change the Keychain: …** | Unlock the Keychain of your account, and save the connection again. |
| A table is missing in the sidebar | Right-click the connection, and select **Read the names again**. In an open transaction, commit the changes first. |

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
| <kbd>⌘M</kbd> | Minimize the window |
| <kbd>⌘H</kbd>, <kbd>⌥⌘H</kbd> | Hide Yorozu, or hide the other apps |
| <kbd>⌘Q</kbd> | Quit Yorozu |

### Sidebar

The shortcuts also work in the lists and the trees of the other pages.

| Shortcut | Action |
| --- | --- |
| <kbd>↑</kbd>, <kbd>↓</kbd> | Select the previous or the next name |
| <kbd>→</kbd>, <kbd>←</kbd> | Show or hide the content of a name |
| <kbd>Return</kbd> | Open the selected name |

### Rows, documents, and elements

| Shortcut | Action |
| --- | --- |
| <kbd>Return</kbd> | Edit the value |
| <kbd>⌥⌘⌫</kbd> | Set the value to `NULL` |
| <kbd>⇧⌘N</kbd> | Add a row |
| <kbd>⌘D</kbd> | Duplicate the selected rows |
| <kbd>⌘⌫</kbd> | Delete or keep the selected rows |
| <kbd>⌘Z</kbd>, <kbd>⇧⌘Z</kbd> | Undo or redo a change |
| <kbd>⌘↓</kbd> | Go to the referenced row |
| <kbd>⌘↑</kbd> | Go back |
| <kbd>⌘A</kbd> | Select all rows |
| <kbd>⌘C</kbd> | Copy the selected cells |
| <kbd>⇧</kbd> with an arrow key | Select more cells |
| <kbd>⇧F10</kbd> | Open the menu of the selected cell |
| <kbd>⌘S</kbd> | Review the changes |
| <kbd>⇧⌘E</kbd> | Export the rows |

### Editing field

| Shortcut | Action |
| --- | --- |
| <kbd>Return</kbd> | Accept the value. In a field with several lines, add a line. |
| <kbd>⌘Return</kbd> | Accept the value |
| <kbd>Tab</kbd>, <kbd>⇧Tab</kbd> | Accept the value, and edit the next or the previous column |
| <kbd>Esc</kbd> | Close the field without a change |
| <kbd>⌘Z</kbd>, <kbd>⇧⌘Z</kbd> | Undo or redo the typing |
| <kbd>⌘⌫</kbd> | Delete the text before the insertion point in the line |

### Editor for SQL and commands

| Shortcut | Action |
| --- | --- |
| <kbd>⌘Return</kbd> | Run the selected text, or the statement at the cursor |
| <kbd>⇧⌘Return</kbd> | Run all statements |
| <kbd>⌘.</kbd> | Stop the running statement |
| <kbd>⌥⌘E</kbd> | See the plan of the statement |
| <kbd>⇧⌘F</kbd> | Format the SQL statements |
| <kbd>⌘/</kbd> | Make the line a comment, or remove the comment sign |
| <kbd>⌃Space</kbd> | Complete a name |
| <kbd>⌘F</kbd> | Search in the text |
