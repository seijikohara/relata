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
| Remove one condition or all conditions | Click **×** in the condition, or click **Clear**. |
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
- **MongoDB without a replica set:** A single server has no transactions. If an edit fails, the earlier edits of the sheet stay, and Yorozu shows how many edits the server applied.
- **Elasticsearch and OpenSearch:** The servers have no transactions. If an edit fails, the earlier edits of the sheet stay, and Yorozu shows how many edits the server applied.
- **Stop:** To stop during the work, click **Stop**.

### Solve a conflict with another user

Each command contains the values that you saw. If another user changed a value in the meantime, the server refuses the change.

- **Changed value:** The sheet shows **The database has … now.** or **The server has … now.** below the change.
- **Deleted row:** The sheet shows **The database does not have this row any more.**
- **Next step:** Close the sheet, press <kbd>⌘R</kbd> to read the rows again, and correct your changes.

### Undo applied changes

After the success, a message offers **Undo…** for 8 seconds. The button opens a sheet with the commands that restore the earlier state.

- **Missing offer:** The message has no button if the server cannot restore the earlier state exactly.
- **Deleted rows of other tables:** Yorozu cannot restore rows that the database deleted or changed because of your deletion. The sheet names the tables before you apply the changes.
- **Part of the changes:** If the server applied only a part, the sheet offers **Undo … changes…** for the part.

### Handle an interrupted answer

If the connection ends while the server applies changes, Yorozu cannot know the result. The sheet then says that the server can have the changes, or possibly has the changes.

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
- **More rows:** A result pauses after 1,000 rows by default. To continue, click **Load 1,000 more**.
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

### Filter documents

Type a condition in the field above the table, and press <kbd>Return</kbd>.

| Database | Syntax | Example |
| --- | --- | --- |
| MongoDB | Query of MongoDB | `{price: {$gt: 20}}` |
| Elasticsearch and OpenSearch | Lucene | `status:open AND total:>100` |
| Elasticsearch and OpenSearch | Query in JSON | `{"term": {"status": "open"}}` |

- **Order:** Type the fields in the second field, such as `name, created desc`. You can also click the arrows in the header.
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
