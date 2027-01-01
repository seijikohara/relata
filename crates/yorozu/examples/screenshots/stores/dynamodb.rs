//! Tables of DynamoDB with the orders and the customers of the shop.

#[path = "dynamodb/condition.rs"]
mod condition;
#[path = "dynamodb/content.rs"]
mod content;
#[path = "dynamodb/failure.rs"]
mod failure;
#[path = "dynamodb/parser.rs"]
mod parser;
#[path = "dynamodb/statement.rs"]
mod statement;
#[path = "dynamodb/table.rs"]
mod table;
#[path = "dynamodb/transaction.rs"]
mod transaction;

use serde_json::{Value, json};
use yorozu_core::{Data, Password, Server, Target};

use super::{
    Sample,
    host::{self, Answer, Message, Service},
    remote::Remote,
};
use failure::Failure;
use table::{Key, Kind, Table};

pub const REGION: &str = "ap-northeast-1";
/// The sign-in of the example. The sample server accepts every signature.
pub const ACCESS_KEY: &str = "EXAMPLE-KEY";
const SECRET_KEY: &str = "example-secret";
/// The start of the header with the operation.
const SERVICE: &str = "DynamoDB_20120810.";
const NEW_TABLE: &str = "CreateTable";
const STATEMENT: &str = "ExecuteStatement";
const TRANSACTION: &str = "TransactWriteItems";

/// The server, and the connection to it.
pub type Archive = Remote<Account>;

/// The tables of an account in one region, in the order of their names.
#[derive(Clone, Default)]
pub struct Account {
    tables: Vec<Table>,
}

impl Account {
    fn table(&self, name: &str) -> Result<&Table, Failure> {
        let table = self.tables.iter().find(|table| table.name == name);
        table.ok_or_else(|| failure::missing_table(name))
    }

    fn table_mut(&mut self, name: &str) -> Result<&mut Table, Failure> {
        let table = self.tables.iter_mut().find(|table| table.name == name);
        table.ok_or_else(|| failure::missing_table(name))
    }

    fn run(&mut self, operation: &str, request: &Value) -> Result<Value, Failure> {
        let name = request["TableName"].as_str().unwrap_or_default();
        match operation {
            "ListTables" => Ok(self.list(request)),
            "DescribeTable" => Ok(json!({ "Table": self.table(name)?.describe() })),
            "DescribeTimeToLive" => Ok(self.table(name)?.time_to_live()),
            "DescribeContinuousBackups" => Ok(self.table(name)?.backups()),
            "Scan" => self.table(name)?.scan(request),
            "BatchGetItem" => self.items(&request["RequestItems"]),
            NEW_TABLE => self.create(name, &request["KeySchema"]),
            STATEMENT => statement::run(self, request),
            TRANSACTION => transaction::run(self, request),
            _ => Err(failure::unknown_operation()),
        }
    }

    /// Reads items by their keys. The answer leaves out the missing ones.
    fn items(&self, requests: &Value) -> Result<Value, Failure> {
        let mut answer = json!({ "Responses": {}, "UnprocessedKeys": {} });
        for (name, request) in requests.as_object().into_iter().flatten() {
            answer["Responses"][name] = json!(self.table(name)?.find(&request["Keys"]));
        }
        Ok(answer)
    }

    /// Creates an empty table. The example knows only tables with the text `id` as their key.
    fn create(&mut self, name: &str, schema: &Value) -> Result<Value, Failure> {
        if *schema != json!([{ "AttributeName": "id", "KeyType": "HASH" }]) {
            return Err(failure::invalid("The key of a new table must be id"));
        }
        let keys = vec![Key::new("id", Kind::Text)];
        let table = Table::new(name, keys, std::iter::empty());
        let answer = json!({ "TableDescription": table.describe() });
        let position = self.tables.partition_point(|table| *table.name < *name);
        self.tables.insert(position, table);
        Ok(answer)
    }

    fn list(&self, request: &Value) -> Value {
        let after = request["ExclusiveStartTableName"].as_str();
        let limit = request["Limit"].as_u64().unwrap_or(100) as usize;
        let names = self.tables.iter().map(|table| table.name.as_str());
        let mut names: Vec<&str> = names
            .filter(|name| after.is_none_or(|after| *name > after))
            .collect();
        let has_more = names.len() > limit;
        names.truncate(limit);
        let mut answer = json!({ "TableNames": names });
        if let Some(last) = names.last().filter(|_| has_more) {
            answer["LastEvaluatedTableName"] = json!(last);
        }
        answer
    }
}

impl Service for Account {
    fn answer(&mut self, message: Message<'_>) -> Answer {
        let operation = message.operation.trim_start_matches(SERVICE);
        let request = serde_json::from_str(message.body).unwrap_or_default();
        let (status, answer) = match self.run(operation, &request) {
            Ok(answer) => (200, answer),
            Err(Failure(answer)) => (400, answer),
        };
        Answer {
            status,
            body: host::json(&answer.to_string()),
        }
    }

    fn change(message: Message<'_>) -> Option<String> {
        let operation = message.operation.trim_start_matches(SERVICE);
        match operation {
            STATEMENT => {
                let request: Value = serde_json::from_str(message.body).ok()?;
                let statement = request["Statement"].as_str()?;
                statement::is_change(statement).then(|| statement.to_owned())
            }
            NEW_TABLE | TRANSACTION => Some(operation.to_owned()),
            _ => None,
        }
    }
}

fn start(account: Account) -> Archive {
    Remote::start(account, Password::text(SECRET_KEY), |server| {
        Target::DynamoDb(Server {
            user: ACCESS_KEY.to_owned(),
            database: Some(REGION.to_owned()),
            ..server
        })
    })
}

impl Sample<Archive> {
    pub fn new() -> Self {
        Self::with(start(content::create()))
    }

    /// Creates an account without a table.
    pub fn empty() -> Self {
        Self::with(start(Account::default()))
    }

    /// Sends a request like another user, and returns the status and the JSON of the answer.
    pub fn send(&self, operation: &str, body: &str) -> (u16, Data) {
        self.data().host.send(Message {
            method: "POST",
            path: "/",
            operation,
            body,
        })
    }

    /// Runs a statement of PartiQL like another user, and returns the items.
    pub fn execute(&self, statement: &str) -> Vec<Data> {
        let body = json!({ "Statement": statement }).to_string();
        let (status, answer) = self.send(STATEMENT, &body);
        assert_eq!(status, 200, "{statement}: {}", answer.to_text());
        match answer.get("Items") {
            Some(Data::Array(items)) => items.clone(),
            _ => Vec::new(),
        }
    }

    /// Returns the operations and the statements that changed something.
    pub fn changes(&self) -> Vec<String> {
        self.data().host.changes()
    }
}
