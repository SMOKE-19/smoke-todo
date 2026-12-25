//! Desktop screen operations delegate transaction and verification rules to the store.
use crate::{Status, Store};
use anyhow::Result;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

pub const STATUSES: &[&str] = &[
    "INBOX",
    "TODO",
    "IN_PROGRESS",
    "WAITING",
    "DONE",
    "CANCELLED",
    "ARCHIVED",
];

pub fn board(store: &Store, project: Option<&str>, limit: usize, offset: usize) -> Result<Value> {
    let mut columns = json!({});
    for &status in STATUSES {
        columns[status] = store.query(
            "board",
            json!({"status":status, "checks":true, "project":project, "limit":limit, "offset":offset}),
        )?;
    }
    Ok(columns)
}

pub fn search(store: &Store, q: &str, limit: usize, offset: usize) -> Result<Value> {
    store.query("search", json!({"q":q, "limit":limit, "offset":offset}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoveCard {
    #[serde(default = "Uuid::new_v4")]
    pub key: Uuid,
    pub id: String,
    pub revision: i64,
    pub status: Status,
    pub before_id: Option<String>,
    #[serde(default)]
    pub confirmed: bool,
}

pub fn move_card(store: &Store, movement: MoveCard) -> Result<Value> {
    store.command(json!({
        "op":"move_task", "key":movement.key, "id":movement.id,
        "revision":movement.revision, "status":movement.status,
        "before_id":movement.before_id, "confirmed":movement.confirmed,
    }))
}

/// Map an opaque, client-generated retry token into Store's UUID namespace.
pub fn command_key(token: &str) -> Result<Uuid> {
    use sha2::{Digest, Sha256};
    anyhow::ensure!((1..=128).contains(&token.len()), "Invalid command key");
    let hash = Sha256::new()
        .chain_update(b"smoke-todo/v1/")
        .chain_update(token)
        .finalize();
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash[..16]);
    Ok(Uuid::from_bytes(bytes))
}

pub fn create(store: &Store, key: Uuid, title: &str) -> Result<Value> {
    store.command(json!({"op":"create_task", "key":key, "fields":{"title":title}}))
}
