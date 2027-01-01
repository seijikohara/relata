//! Compares the changes with the keys, and collects the commands.

use std::{collections::HashMap, sync::Arc};

use redis::Value;

use super::{
    super::{
        changes::{Words, commands, marker, words},
        check::{check_entries, check_json, end, number},
        commands::CommandTable,
        read::{exact_document, number_of},
        reply::{bytes, integer, items, natural, score, text},
        scan::{kind, length_command},
        wire::{Wire, command, convert},
    },
    Prepared,
    state::{Item, State, conflict, exists, is_missing, missing, require, taken},
    undo::{Document, Undo},
};
use crate::{Error, KeyChange, KeyItems, KeyKind, KeyName};

/// The memory for the deleted keys of one transaction. The user cannot undo the deletion
/// of a larger key.
const MAX_DUMPS: u64 = 16 * 1024 * 1024;
/// The start of the text of a server that does not know a command.
const UNKNOWN_COMMAND: &str = "unknown command";

/// Collects the changes of a transaction.
pub(super) struct Draft<'a> {
    /// The connection that watches the keys.
    wire: &'a Wire,
    /// Another connection for the dumps. A dump that is too large closes it.
    reader: Arc<Wire>,
    table: &'a CommandTable,
    /// Whether the transaction ignores the end of a key.
    misses_expiry: bool,
    states: HashMap<KeyName, State>,
    prepared: Prepared,
    dump_space: u64,
}

impl<'a> Draft<'a> {
    pub fn new(
        wire: &'a Wire,
        reader: Arc<Wire>,
        table: &'a CommandTable,
        misses_expiry: bool,
    ) -> Self {
        Self {
            wire,
            reader,
            table,
            misses_expiry,
            states: HashMap::new(),
            prepared: Prepared {
                commands: Vec::new(),
                undo: Vec::new(),
            },
            dump_space: MAX_DUMPS,
        }
    }

    pub fn finish(self) -> Prepared {
        self.prepared
    }

    /// Checks a change against the state after the earlier changes, and adds its commands.
    pub async fn add(&mut self, change: &KeyChange) -> Result<(), Error> {
        let name = super::name(change);
        let mut state = match self.states.remove(name) {
            Some(state) => state,
            None => {
                let state = self.load(name).await?;
                self.check_expiry(change, &state)?;
                state
            }
        };
        let mut more = Vec::new();
        let undo = match change {
            KeyChange::Create {
                items, expires_in, ..
            } => {
                is_missing(name, &state)?;
                self.check(items)?;
                state = State::created(items, end(*expires_in)?);
                Some(Undo::Change(KeyChange::Delete { name: name.clone() }))
            }
            KeyChange::Restore { expires_at, .. } => {
                is_missing(name, &state)?;
                state = State {
                    kind: Some(KeyItems::Unknown.kind()),
                    is_changed: true,
                    expires_at: *expires_at,
                    ..State::default()
                };
                Some(Undo::Change(KeyChange::Delete { name: name.clone() }))
            }
            KeyChange::Delete { .. } => {
                exists(name, &state)?;
                Some(self.remove(name, &mut state).await)
            }
            KeyChange::Rename { to, .. } => {
                exists(name, &state)?;
                let target = match self.states.remove(to) {
                    Some(state) => state,
                    None if to == name => return Err(taken(to)),
                    None => self.load(to).await?,
                };
                is_missing(to, &target)?;
                self.states.insert(to.clone(), state);
                state = missing();
                Some(Undo::Change(KeyChange::Rename {
                    name: to.clone(),
                    to: name.clone(),
                }))
            }
            KeyChange::SetExpiry { expires_in, .. } => {
                exists(name, &state)?;
                let before = state.expires_at;
                state.expires_at = end(*expires_in)?;
                state.is_changed = true;
                match (before, expires_in) {
                    (None, None) => None,
                    (None, Some(_)) => Some(Undo::Change(KeyChange::SetExpiry {
                        name: name.clone(),
                        expires_in: None,
                    })),
                    // The change has a time from now, so it cannot restore an earlier end.
                    (Some(_), _) => Some(Undo::Impossible),
                }
            }
            KeyChange::SetText { before, after, .. } => {
                require(name, &state, KeyKind::Text)?;
                self.compare_text(name, &state, before).await?;
                state.text = Some(after.clone());
                state.is_changed = true;
                Some(Undo::Change(KeyChange::SetText {
                    name: name.clone(),
                    before: after.clone(),
                    after: before.clone(),
                }))
            }
            KeyChange::SetJson { before, after, .. } => {
                require(name, &state, KeyKind::Json)?;
                check_json(after)?;
                let current = match (&state.document, &state.origin) {
                    (Some(document), _) => document.clone(),
                    (None, Some(origin)) => {
                        exact_document(&self.ask(words!["JSON.GET", origin.0]).await?)?
                    }
                    (None, None) => return Err(conflict(name)),
                };
                if current != *before {
                    return Err(conflict(name));
                }
                // The command for the document is the first one of the change.
                let command = self.prepared.commands.len() + 1;
                more.push(words!["JSON.GET", name.0]);
                // The extension can remove the expiry together with the old document.
                if let Some(end) = state.expires_at {
                    more.push(words!["PEXPIREAT", name.0, end.to_string()]);
                }
                state.document = Some(after.clone());
                state.is_changed = true;
                let earlier = state.document_command.replace(command);
                Some(Undo::Document {
                    name: name.clone(),
                    before: command,
                    after: earlier
                        .map_or_else(|| Document::Known(before.clone()), Document::Stored),
                })
            }
            KeyChange::AddEntry { fields, .. } => {
                require(name, &state, KeyKind::Stream)?;
                if fields.is_empty() {
                    return Err(empty());
                }
                state.length += 1;
                state.is_changed = true;
                Some(Undo::Entry {
                    name: name.clone(),
                    command: self.prepared.commands.len(),
                })
            }
            KeyChange::RemoveEntry { id, .. } => {
                require(name, &state, KeyKind::Stream)?;
                let found = match &state.origin {
                    Some(origin) => self.ask(words!["XRANGE", origin.0, id, id]).await?,
                    None => Value::Nil,
                };
                if items(found).is_empty() {
                    return Err(Error::Conflict(format!("the entry {id} of the key {name}")));
                }
                state.length = state.length.saturating_sub(1);
                state.is_changed = true;
                // The server accepts only entries that are newer than all earlier ones.
                Some(Undo::Impossible)
            }
            KeyChange::SetItem {
                index,
                before,
                after,
                ..
            } => {
                self.set_item(name, &mut state, *index, before, after.as_ref())
                    .await?
            }
            KeyChange::Push { item, is_first, .. } => {
                require(name, &state, KeyKind::List)?;
                state.items.push(item.clone(), *is_first, state.length);
                let index = if *is_first { 0 } else { state.length };
                state.length += 1;
                state.is_changed = true;
                Some(Undo::Change(KeyChange::SetItem {
                    name: name.clone(),
                    index,
                    before: item.clone(),
                    after: None,
                }))
            }
            KeyChange::SetField {
                field,
                before,
                after,
                renamed_from,
                ..
            } => {
                let values = (before.as_ref(), after.as_ref());
                let (undo, command) = self
                    .set_field(name, &mut state, field, values, renamed_from.as_ref())
                    .await?;
                more.extend(command);
                undo
            }
            KeyChange::SetMember {
                member, is_member, ..
            } => {
                self.set_member(name, &mut state, member, *is_member)
                    .await?
            }
            KeyChange::SetScore {
                member,
                before,
                after,
                ..
            } => {
                self.set_score(name, &mut state, member, before.as_ref(), after.as_ref())
                    .await?
            }
        };
        self.states.insert(name.clone(), state);
        self.prepared.commands.extend(commands(change, marker()));
        self.prepared.commands.extend(more);
        self.prepared.undo.extend(undo);
        Ok(())
    }

    /// Reads the state of a key from the server.
    async fn load(&self, name: &KeyName) -> Result<State, Error> {
        let requests = [
            words!["TYPE", name.0],
            words!["PEXPIRETIME", name.0],
            words!["PTTL", name.0],
            words!["TIME"],
        ];
        let answers = self.wire.requests(&requests.map(command)).await?;
        let [type_name, end, time, now] = answers.as_slice() else {
            return Err(Error::ConnectionLost(
                "The answer is not complete.".to_owned(),
            ));
        };
        if let Value::ServerError(error) = type_name {
            return Err(convert(error));
        }
        let text = text(type_name).unwrap_or_default();
        let Some(kind) = kind(&text) else {
            return Ok(State::default());
        };
        let length = match length_command(kind) {
            Some(length) => natural(&self.ask(words![length, name.0]).await?),
            None => None,
        };
        // A server before version 7 tells only the remaining time.
        let end = natural(end).or_else(|| {
            let now = items(now.clone());
            Some(natural(now.first()?)? * 1000 + natural(now.get(1)?)? / 1000 + natural(time)?)
        });
        Ok(State {
            kind: Some(kind),
            origin: Some(name.clone()),
            expires_at: end,
            length: length.unwrap_or_default(),
            ..State::default()
        })
    }

    /// Refuses the change of a key that can end during the transaction, if the server does
    /// not notice the end. A command would then create a new key that never ends.
    fn check_expiry(&self, change: &KeyChange, state: &State) -> Result<(), Error> {
        let is_new = matches!(change, KeyChange::Create { .. } | KeyChange::Restore { .. });
        if self.misses_expiry && state.expires_at.is_some() && !is_new {
            return Err(Error::NotPossible(
                "Redis before version 6.0.9 cannot protect the change of a key with an expiry, so \
                 Yorozu changed nothing. Update the server."
                    .to_owned(),
            ));
        }
        Ok(())
    }

    async fn ask(&self, words: Words) -> Result<Value, Error> {
        self.wire.send(&command(words)).await
    }

    /// Marks a key as deleted, and returns how to restore it.
    async fn remove(&mut self, name: &KeyName, state: &mut State) -> Undo {
        let state = std::mem::replace(state, missing());
        let dump = match (&state.origin, state.is_changed) {
            (Some(origin), false) => self.dump(origin).await,
            _ => None,
        };
        dump.map_or(Undo::Impossible, |dump| {
            Undo::Change(KeyChange::Restore {
                name: name.clone(),
                dump,
                expires_at: state.expires_at,
            })
        })
    }

    /// Reads the serialized value of a key. Returns `None` if the value is too large, or if
    /// the server does not tell its size.
    async fn dump(&mut self, name: &KeyName) -> Option<Vec<u8>> {
        let size = command(words!["MEMORY", "USAGE", name.0]);
        let size = natural(&self.reader.send(&size).await.ok()?)?;
        if size > self.dump_space {
            return None;
        }
        let dump = command(words!["DUMP", name.0]);
        let dump = bytes(self.reader.send(&dump).await.ok()?)?;
        let size = u64::try_from(dump.len()).ok()?;
        self.dump_space = self.dump_space.checked_sub(size)?;
        Some(dump)
    }

    async fn compare_text(
        &self,
        name: &KeyName,
        state: &State,
        before: &[u8],
    ) -> Result<(), Error> {
        let is_same = match (&state.text, &state.origin) {
            (Some(text), _) => text == before,
            // A text with another length does not have to travel.
            (None, Some(origin)) if u64::try_from(before.len()) == Ok(state.length) => {
                bytes(self.ask(words!["GET", origin.0]).await?).as_deref() == Some(before)
            }
            _ => false,
        };
        if is_same { Ok(()) } else { Err(conflict(name)) }
    }

    async fn set_item(
        &mut self,
        name: &KeyName,
        state: &mut State,
        index: u64,
        before: &Vec<u8>,
        after: Option<&Vec<u8>>,
    ) -> Result<Option<Undo>, Error> {
        require(name, state, KeyKind::List)?;
        let current = match (state.items.find(index), &state.origin) {
            _ if index >= state.length => None,
            (Item::Known(item), _) => Some(item.to_vec()),
            (Item::Stored(index), Some(origin)) => bytes(
                self.ask(words!["LINDEX", origin.0, index.to_string()])
                    .await?,
            ),
            (Item::Stored(_), None) => None,
        };
        if current.as_ref() != Some(before) {
            return Err(Error::Conflict(format!(
                "the element {index} of the key {name}"
            )));
        }
        if let Some(after) = after {
            state.items.replace(index, after.clone());
            state.is_changed = true;
            return Ok(Some(Undo::Change(KeyChange::SetItem {
                name: name.clone(),
                index,
                before: after.clone(),
                after: Some(before.clone()),
            })));
        }
        // The server deletes a key without elements.
        if state.length == 1 {
            return Ok(Some(self.remove(name, state).await));
        }
        state.items.remove(index);
        state.length -= 1;
        state.is_changed = true;
        // The server adds elements only at the start and at the end.
        Ok(Some(if index == 0 || index == state.length {
            Undo::Change(KeyChange::Push {
                name: name.clone(),
                item: before.clone(),
                is_first: index == 0,
            })
        } else {
            Undo::Impossible
        }))
    }

    /// Returns also a command that keeps the expiry of the field, or of the field on the server
    /// that the value is from. The values are the earlier one and the new one.
    async fn set_field(
        &mut self,
        name: &KeyName,
        state: &mut State,
        field: &Vec<u8>,
        (before, after): (Option<&Vec<u8>>, Option<&Vec<u8>>),
        renamed_from: Option<&Vec<u8>>,
    ) -> Result<(Option<Undo>, Option<Vec<Vec<u8>>>), Error> {
        require(name, state, KeyKind::Hash)?;
        // A new field has no expiry of its own.
        let earlier_end = match before {
            Some(_) => self.current_end(state, field).await?,
            None => None,
        };
        let end = match (after, renamed_from, &state.origin) {
            (Some(_), None, _) => earlier_end,
            // An earlier change can have given the same name to another value already, so the
            // server tells the expiry from before the transaction.
            (Some(_), Some(source), Some(origin)) => self.field_end(origin, source).await?,
            (None, _, _) | (_, _, None) => None,
        };
        let current = match (state.fields.get(field), &state.origin) {
            (Some(value), _) => value.clone(),
            (None, Some(origin)) => bytes(self.ask(words!["HGET", origin.0, field]).await?),
            (None, None) => None,
        };
        if current.as_ref() != before {
            let field = KeyName(field.clone());
            return Err(Error::Conflict(format!(
                "the field {field} of the key {name}"
            )));
        }
        let undo = match (before, after) {
            (None, None) => return Ok((None, None)),
            (Some(_), None) if state.length == 1 => {
                return Ok((Some(self.remove(name, state).await), None));
            }
            // The change cannot restore another expiry of the field.
            (Some(_), _) if earlier_end != end => Undo::Impossible,
            _ => Undo::Change(KeyChange::SetField {
                name: name.clone(),
                field: field.clone(),
                before: after.cloned(),
                after: before.cloned(),
                renamed_from: None,
            }),
        };
        match (before, after) {
            (None, Some(_)) => state.length += 1,
            (Some(_), None) => state.length -= 1,
            _ => {}
        }
        state.fields.insert(field.clone(), after.cloned());
        state.is_changed = true;
        match end {
            Some(end) => state.field_ends.insert(field.clone(), end),
            None => state.field_ends.remove(field),
        };
        let end =
            end.map(|end| words!["HPEXPIREAT", name.0, end.to_string(), "FIELDS", "1", field]);
        Ok((Some(undo), end))
    }

    /// Returns the end of a field after the earlier changes of the transaction.
    async fn current_end(&self, state: &State, field: &[u8]) -> Result<Option<i64>, Error> {
        match &state.origin {
            Some(origin) if !state.fields.contains_key(field) => {
                self.field_end(origin, field).await
            }
            _ => Ok(state.field_ends.get(field).copied()),
        }
    }

    /// Returns the end of a field in milliseconds since 1970, or `None` for a field that
    /// stays.
    async fn field_end(&self, name: &KeyName, field: &[u8]) -> Result<Option<i64>, Error> {
        if self.table.has("hpexpiretime") == Some(false) {
            return Ok(None);
        }
        let request = words!["HPEXPIRETIME", name.0, "FIELDS", "1", field];
        match self.wire.request(&command(request)).await? {
            Value::ServerError(error) if is_unknown(&error) => Ok(None),
            Value::ServerError(error) => Err(Error::NotPossible(format!(
                "Yorozu cannot read the expiry of the field, and the change would remove it: {}. \
                 Yorozu changed nothing. Ask for the permission to use HPEXPIRETIME.",
                convert(&error)
            ))),
            times => {
                let end = items(times).first().and_then(integer);
                Ok(end.filter(|time| *time > 0))
            }
        }
    }

    async fn set_member(
        &mut self,
        name: &KeyName,
        state: &mut State,
        member: &Vec<u8>,
        is_member: bool,
    ) -> Result<Option<Undo>, Error> {
        require(name, state, KeyKind::Set)?;
        let current = match (state.members.get(member), &state.origin) {
            (Some(is_member), _) => *is_member,
            (None, Some(origin)) => {
                integer(&self.ask(words!["SISMEMBER", origin.0, member]).await?) == Some(1)
            }
            (None, None) => false,
        };
        if current == is_member {
            return Ok(None);
        }
        if !is_member && state.length == 1 {
            return Ok(Some(self.remove(name, state).await));
        }
        state.length = if is_member {
            state.length + 1
        } else {
            state.length - 1
        };
        state.members.insert(member.clone(), is_member);
        state.is_changed = true;
        Ok(Some(Undo::Change(KeyChange::SetMember {
            name: name.clone(),
            member: member.clone(),
            is_member: !is_member,
        })))
    }

    async fn set_score(
        &mut self,
        name: &KeyName,
        state: &mut State,
        member: &Vec<u8>,
        before: Option<&String>,
        after: Option<&String>,
    ) -> Result<Option<Undo>, Error> {
        require(name, state, KeyKind::SortedSet)?;
        let new = after.map(|text| number(text)).transpose()?;
        let current = match (state.scores.get(member), &state.origin) {
            (Some(score), _) => *score,
            (None, Some(origin)) => number_of(&self.ask(words!["ZSCORE", origin.0, member]).await?),
            (None, None) => None,
        };
        if current != before.map(|text| number(text)).transpose()? {
            let member = KeyName(member.clone());
            return Err(Error::Conflict(format!(
                "the element {member} of the key {name}"
            )));
        }
        match (current, new) {
            (None, None) => return Ok(None),
            (Some(_), None) if state.length == 1 => {
                return Ok(Some(self.remove(name, state).await));
            }
            (None, Some(_)) => state.length += 1,
            (Some(_), None) => state.length -= 1,
            _ => {}
        }
        state.scores.insert(member.clone(), new);
        state.is_changed = true;
        Ok(Some(Undo::Change(KeyChange::SetScore {
            name: name.clone(),
            member: member.clone(),
            before: new.map(score),
            after: current.map(score),
        })))
    }

    /// Checks the elements of a new key. The server would find some of the problems only in
    /// the middle of the transaction.
    fn check(&self, items: &KeyItems) -> Result<(), Error> {
        match items {
            KeyItems::Text(_) => Ok(()),
            KeyItems::Unknown => Err(Error::NotPossible(
                "Yorozu cannot create a key of an unknown type.".to_owned(),
            )),
            items if items.is_empty() => Err(empty()),
            KeyItems::SortedSet(items) => items
                .iter()
                .try_for_each(|(_, score)| number(score).map(|_| ())),
            KeyItems::Stream(entries) if entries.iter().any(|entry| entry.fields.is_empty()) => {
                Err(empty())
            }
            KeyItems::Stream(entries) => check_entries(entries),
            KeyItems::Json(document) => {
                if self.table.has("JSON.SET") == Some(false) {
                    let text = "The server has no extension for JSON documents. Create a text.";
                    return Err(Error::NotPossible(text.to_owned()));
                }
                check_json(document)
            }
            _ => Ok(()),
        }
    }
}

fn is_unknown(error: &redis::ServerError) -> bool {
    let text = error.details().unwrap_or_default();
    text.get(..UNKNOWN_COMMAND.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(UNKNOWN_COMMAND))
}

fn empty() -> Error {
    Error::NotPossible("The server stores no empty value. Add at least one element.".to_owned())
}
