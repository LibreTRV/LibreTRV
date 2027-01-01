//! Admin operations on a whole account: restore a snapshot of its profile, export everything
//! the store holds about it, and erase it on request. Also a claim given to many accounts at
//! once.

use rusqlite::{Connection, OptionalExtension, params, types::ValueRef};
use serde_json::{Map, Value, json};

use crate::Store;
use crate::accounts;
use crate::audit::{self, Actor, AuditRecord};
use crate::claims::{self, ClaimRow};
use crate::encoding;
use crate::error::{Result, StoreError};
use crate::ids::{AccountId, WorldId};
use crate::items::{self, ItemRow};
use crate::ledger::ItemSource;
use crate::market;
use crate::profile::{
    self, CANONICAL_FORMAT, Character, CollectionEntry, InventoryItem, ProfileMeta, Profiles,
};
use crate::shop::{self, Currency, Wallet};
use crate::worlds;

/// The audit action of [`Profiles::restore`].
pub const RESTORE_ACTION: &str = "account.restore";
/// The audit action of [`Store::erase_account`].
pub const ERASE_ACTION: &str = "account.delete";
/// The audit action of [`Store::reset_everyone`].
pub const RESET_EVERYONE_ACTION: &str = "players.reset";
/// The reason in the ledger where [`Store::wipe_bench_accounts`] closes a balance.
const BENCH_ACTION: &str = "bench";
/// The audit action of [`crate::Claims::add_to_many`].
pub const GIFT_ALL_ACTION: &str = "claims.grant_all";

/// The tables whose rows an erasure keeps under the account's id: append-only ledgers, and the
/// clubs' records of their members (`club_` tables).
const KEPT: [&str; 3] = ["wallet_ledger", "trade_log", "market_log"];
/// What [`Store::reset_everyone`] empties beside the profiles: what players built, and what they
/// are to one another.
const SHARED: [&str; 21] = [
    "club_accounts",
    "club_blocks",
    "club_chest_items",
    "club_donations",
    "club_fixtures",
    "club_heroes",
    "club_log",
    "club_members",
    "club_ranks",
    "club_vaults",
    "club_zone_builders",
    "club_zones",
    "clubs",
    "code_redemptions",
    "commons_items",
    "commons_takes",
    "contest_standings",
    "cornerstone_slots",
    "cornerstones",
    "friends",
    "world_likes",
];
/// The accounts of players, which the load test's and the erased ones are not.
const PLAYERS: &str =
    "glyph_account_id NOT LIKE 'bench:%' AND glyph_account_id NOT LIKE 'erased:%'";
/// The columns never exported: a login's password hash.
const SECRET_COLUMNS: [&str; 1] = ["password_hash"];
/// The column of a setup code's account, a credential of that account alone: an erasure deletes
/// the code rather than empty it (its kind needs the account).
const SETUP_CODE_ACCOUNT: (&str, &str) = ("auth_codes", "account_id");
/// The tables never exported: login tickets, kept sign-ins and codes, which are credentials.
const SECRET_TABLES: [&str; 3] = ["auth_tickets", "kept_sign_ins", "auth_codes"];
/// A blob longer than this is exported as its length and SHA-256 (a cornerstone's voxels).
const BLOB_INLINE: usize = 1024;

/// What [`Profiles::restore`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreReport {
    /// The snapshot put back.
    pub snapshot: i64,
    /// The snapshot taken of the profile it replaced, which a restore of it undoes.
    pub replaced: i64,
    /// Hex SHA-256 of the canonical profile before.
    pub before_hash: String,
    /// Hex SHA-256 of the canonical profile after.
    pub after_hash: String,
}

/// What [`Store::erase_account`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EraseReport {
    /// Rows deleted.
    pub deleted: u64,
    /// Rows whose column naming the account was emptied.
    pub emptied: u64,
    /// Rows kept under the account's id (ledgers, clubs).
    pub kept: u64,
}

/// How many of what [`Store::reset_everyone`] takes there are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Everyone {
    pub players: u64,
    /// Players who have chosen their name.
    pub named: u64,
    pub clubs: u64,
    /// Cornerstone slots with a build.
    pub builds: u64,
}

/// Every column naming an account by a foreign key: its table, its name and whether it may be
/// empty (a key column never may, though SQLite reports an `INTEGER PRIMARY KEY` nullable), by
/// table.
fn account_columns(conn: &Connection) -> Result<Vec<(String, String, bool)>> {
    let mut statement = conn.prepare(
        "SELECT m.name, f.\"from\", i.\"notnull\" OR i.pk > 0 FROM sqlite_schema m
         JOIN pragma_foreign_key_list(m.name) f
         JOIN pragma_table_info(m.name) i ON i.name = f.\"from\"
         WHERE m.type = 'table' AND f.\"table\" = 'accounts' ORDER BY m.name, f.\"from\"",
    )?;
    let columns = statement.query_map([], |row| {
        Ok((row.get(0)?, row.get(1)?, !row.get::<_, bool>(2)?))
    })?;
    Ok(columns.collect::<rusqlite::Result<_>>()?)
}

/// The rows of `table` whose `column` is `account`, each an object by column name.
fn rows_of(conn: &Connection, table: &str, column: &str, account: AccountId) -> Result<Vec<Value>> {
    let mut statement = conn.prepare(&format!("SELECT * FROM {table} WHERE {column} = ?1"))?;
    let names: Vec<String> = statement
        .column_names()
        .iter()
        .map(|&n| n.to_owned())
        .collect();
    let mut rows = statement.query([account])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let mut object = Map::new();
        for (index, name) in names.iter().enumerate() {
            if SECRET_COLUMNS.contains(&name.as_str()) {
                continue;
            }
            let value = match row.get_ref(index)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(n) => json!(n),
                ValueRef::Real(x) => json!(x),
                ValueRef::Text(text) => json!(String::from_utf8_lossy(text)),
                ValueRef::Blob(bytes) if bytes.len() <= BLOB_INLINE => {
                    json!({ "hex": hex::encode(bytes) })
                }
                ValueRef::Blob(bytes) => {
                    json!({ "len": bytes.len(), "sha256": encoding::sha256_hex(bytes) })
                }
            };
            object.insert(name.clone(), value);
        }
        out.push(Value::Object(object));
    }
    Ok(out)
}

/// Empties or deletes, in `tx`, every row naming `account` in `columns` ([`account_columns`]) but
/// those kept ([`KEPT`]).
fn wipe(
    tx: &Connection,
    columns: &[(String, String, bool)],
    account: AccountId,
) -> Result<EraseReport> {
    tx.pragma_update(None, "defer_foreign_keys", "ON")?;
    let mut report = EraseReport::default();
    let count = |n: usize| u64::try_from(n).unwrap_or(u64::MAX);
    // Emptied first, so that a table with both kinds of column keeps the row it empties.
    for (table, column, nullable) in columns {
        let kept = KEPT.contains(&table.as_str()) || table.starts_with("club_");
        let sql = format!("{column} = ?1");
        if kept {
            let n: i64 = tx.query_row(
                &format!("SELECT count(*) FROM {table} WHERE {sql}"),
                [account],
                |row| row.get(0),
            )?;
            report.kept += u64::try_from(n).unwrap_or_default();
        } else if *nullable && (table.as_str(), column.as_str()) != SETUP_CODE_ACCOUNT {
            let n = tx.execute(
                &format!("UPDATE {table} SET {column} = NULL WHERE {sql}"),
                [account],
            )?;
            report.emptied += count(n);
        }
    }
    for (table, column, nullable) in columns {
        let kept = KEPT.contains(&table.as_str()) || table.starts_with("club_");
        let setup = (table.as_str(), column.as_str()) == SETUP_CODE_ACCOUNT;
        if !kept && (!nullable || setup) {
            let n = tx.execute(
                &format!("DELETE FROM {table} WHERE {column} = ?1"),
                [account],
            )?;
            report.deleted += count(n);
        }
    }
    Ok(report)
}

fn everyone(conn: &Connection) -> Result<Everyone> {
    let count = |sql: &str| -> Result<u64> {
        let n: i64 = conn.query_row(sql, [], |row| row.get(0))?;
        Ok(u64::try_from(n).unwrap_or_default())
    };
    let players = format!("SELECT count(*) FROM accounts WHERE {PLAYERS}");
    Ok(Everyone {
        players: count(&players)?,
        named: count(&format!("{players} AND display_name IS NOT NULL"))?,
        clubs: count("SELECT count(*) FROM clubs WHERE disbanded_at IS NULL")?,
        builds: count("SELECT count(*) FROM (SELECT DISTINCT account_id, slot FROM cornerstones)")?,
    })
}

impl Store {
    /// The first `count` accounts of the load test (`bench.set`), made where they are missing and
    /// allowed into worlds until [`Store::wipe_bench_accounts`]. No login names one, as theirs are no
    /// Glyph ids, and no list of accounts shows them. Their ids stay theirs from one test to the
    /// next, so that no player's account ever gets an id a test used.
    pub fn bench_accounts(&mut self, count: u32) -> Result<Vec<AccountId>> {
        let tx = self.conn.transaction()?;
        let mut accounts = Vec::new();
        for n in 1..=count {
            let name = format!("bench:{n}");
            tx.execute(
                "INSERT INTO accounts (glyph_account_id, display_name, allowed, created_at)
                 VALUES (?1, ?2, 1, ?3) ON CONFLICT (glyph_account_id) DO UPDATE SET allowed = 1",
                params![name, format!("Bench {n}"), crate::ts::Ts(crate::ts::now())],
            )?;
            accounts.push(tx.query_row(
                "SELECT id FROM accounts WHERE glyph_account_id = ?1",
                [name],
                |row| Ok(AccountId(row.get(0)?)),
            )?);
        }
        tx.commit()?;
        Ok(accounts)
    }

    /// Deletes all that the load test's accounts still allowed in got, their balances closed in the ledger as an
    /// erased account's. Returns how many of them had any.
    pub fn wipe_bench_accounts(&mut self) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let accounts: Vec<AccountId> = tx
            .prepare(
                "SELECT id FROM accounts WHERE glyph_account_id LIKE 'bench:%' AND allowed = 1",
            )?
            .query_map([], |row| Ok(AccountId(row.get(0)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let columns = account_columns(&tx)?;
        let mut wiped = 0;
        for account in accounts {
            shop::close(&tx, account, BENCH_ACTION)?;
            let report = wipe(&tx, &columns, account)?;
            wiped += usize::from(report.deleted > 0);
        }
        tx.execute(
            "UPDATE accounts SET allowed = 0 WHERE glyph_account_id LIKE 'bench:%'",
            [],
        )?;
        tx.commit()?;
        Ok(wiped)
    }

    /// Who and what [`Store::reset_everyone`] would take.
    pub fn everyone(&self) -> Result<Everyone> {
        everyone(&self.conn)
    }

    /// Puts every player back to the start in one transaction with `actor`'s audit rows: each
    /// profile reset with its snapshot ([`Profiles::reset`]), every cornerstone, friendship and
    /// club with its world gone, and each name free, which its player chooses again at the next
    /// login. Codes can be redeemed again, and referrals count anew. Logins, sanctions, notes, the
    /// ledgers and the worlds that are no club's stay. For a trvd that does not run, as one that
    /// does holds much of this in memory.
    pub fn reset_everyone(&mut self, actor: Actor) -> Result<Everyone> {
        let tx = self.conn.transaction()?;
        tx.pragma_update(None, "defer_foreign_keys", "ON")?;
        let found = everyone(&tx)?;
        let players: Vec<AccountId> = tx
            .prepare(&format!("SELECT id FROM accounts WHERE {PLAYERS}"))?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for player in players {
            profile::reset_in(&tx, actor, player)?;
        }
        tx.execute(
            "UPDATE auth_codes SET uses_left = min(uses, uses_left +
                 (SELECT count(*) FROM code_redemptions WHERE code_id = auth_codes.id))
             WHERE kind = 'redeem'",
            [],
        )?;
        let worlds: Vec<WorldId> = tx
            .prepare("SELECT world_id FROM clubs")?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for table in SHARED {
            tx.execute(&format!("DELETE FROM {table}"), [])?;
        }
        for world in worlds {
            worlds::delete_rows(&tx, world)?;
        }
        tx.execute("UPDATE referrals SET counted_at = NULL", [])?;
        tx.execute(
            &format!("UPDATE accounts SET display_name = NULL, rename_due = 1 WHERE {PLAYERS}"),
            [],
        )?;
        let note = format!(
            "{} players, {} clubs, {} cornerstone builds",
            found.players, found.clubs, found.builds
        );
        audit::note(&tx, actor, RESET_EVERYONE_ACTION, "everyone", &note)?;
        tx.commit()?;
        Ok(found)
    }

    /// Everything the store holds of `account`, as JSON: its account (the Glyph id masked) and,
    /// by `table.column`, every row naming it, but login tickets, codes and password hashes; a
    /// blob past 1 KiB as its length and SHA-256.
    pub fn export_account(&mut self, account: AccountId) -> Result<Value> {
        let found = self
            .accounts()
            .get(account)?
            .ok_or(StoreError::AccountNotFound(account))?;
        let conn = &self.conn;
        let mut tables = Map::new();
        for (table, column, _) in account_columns(conn)? {
            if SECRET_TABLES.contains(&table.as_str()) {
                continue;
            }
            let rows = rows_of(conn, &table, &column, account)?;
            if !rows.is_empty() {
                tables.insert(format!("{table}.{column}"), Value::Array(rows));
            }
        }
        let format = |at| crate::ts::format(at).ok();
        Ok(json!({
            "account": {
                "id": account.0,
                "glyph_account_id": found.masked_glyph_id(),
                "display_name": found.display_name,
                "allowed": found.allowed,
                "created_at": format(found.created_at),
                "last_login": found.last_login.and_then(format),
            },
            "exported_at": crate::ts::format(crate::ts::now()).ok(),
            "tables": tables,
        }))
    }

    /// Erases `account` in one transaction with `actor`'s audit row: each balance
    /// closed in the ledger, its own rows deleted, the others kept or emptied, and the account
    /// left nameless and denied.
    pub fn erase_account(&mut self, actor: Actor, account: AccountId) -> Result<EraseReport> {
        let tx = self.conn.transaction()?;
        accounts::ensure_exists(&tx, account)?;
        shop::close(&tx, account, ERASE_ACTION)?;
        let report = wipe(&tx, &account_columns(&tx)?, account)?;
        tx.execute(
            "UPDATE accounts SET glyph_account_id = 'erased:' || id, display_name = NULL,
                 allowed = 0, last_login = NULL, rename_due = 0,
                 public_profile = 0, off_boards = 0 WHERE id = ?1",
            [account],
        )?;
        let note = format!(
            "{} rows deleted, {} emptied, {} kept under the id",
            report.deleted, report.emptied, report.kept
        );
        audit::note(&tx, actor, ERASE_ACTION, &account.audit_target(), &note)?;
        tx.commit()?;
        Ok(report)
    }
}

/// A title of a snapshot, as [`crate::titles::canonical`] wrote it: its id, whether it is a
/// favourite and seen, where it is worn and when it was given.
type TitleFields = (String, i64, i64, i64, i64);

/// The formats of a snapshot that a restore reads.
const RESTORABLE: std::ops::RangeInclusive<u32> = 7..=CANONICAL_FORMAT;

/// A snapshot's rows, as [`profile::canonical_json`] wrote them.
#[derive(serde::Deserialize)]
struct Snapshot {
    format: u32,
    characters: Vec<Value>,
    inventory: Vec<Value>,
    collections: Vec<Value>,
    profile_meta: Option<Value>,
    items: Vec<ItemRow>,
    wallet: Wallet,
    entitlements: Vec<Value>,
    claims: Vec<ClaimRow>,
    metrics: Vec<(i64, i64)>,
    board_scores: Vec<(i64, i64, f64, i64)>,
    market_listings: Vec<Value>,
    /// None in a snapshot of format 7, which leaves the account's own.
    titles: Option<Vec<TitleFields>>,
    name_colours: Option<Vec<(i64, i64)>>,
}

/// A row of the snapshot and its `modified_locally`.
fn tracked<T: serde::de::DeserializeOwned>(value: &Value) -> Result<(T, bool)> {
    let local = value.get("modified_locally").and_then(Value::as_bool);
    let row = serde_json::from_value(value.clone())
        .map_err(|err| StoreError::Corrupt(format!("a snapshot row does not read: {err}")))?;
    Ok((row, local.unwrap_or(true)))
}

impl Profiles<'_> {
    /// Puts `account`'s snapshot `id` back in one transaction with `actor`'s audit row, after a
    /// snapshot of the profile it replaces. That covers its characters, inventory, collections,
    /// metadata and held items (netted in the item ledger). It also covers balances (moved in
    /// the wallet ledger), entitlements, claims, counters, scores, market listings, titles and
    /// name colours.
    pub fn restore(&mut self, actor: Actor, account: AccountId, id: i64) -> Result<RestoreReport> {
        let tx = self.store.conn.transaction()?;
        accounts::ensure_exists(&tx, account)?;
        let text: Option<String> = tx
            .query_row(
                "SELECT snapshot_json FROM profile_snapshots WHERE id = ?1 AND account_id = ?2",
                params![id, account],
                |row| row.get(0),
            )
            .optional()?;
        let text = text.ok_or_else(|| {
            StoreError::InvalidInput(format!("account {account} has no snapshot {id}"))
        })?;
        let snapshot: Snapshot = serde_json::from_str(&text)
            .map_err(|err| StoreError::Corrupt(format!("snapshot {id} does not read: {err}")))?;
        if !RESTORABLE.contains(&snapshot.format) {
            return Err(StoreError::InvalidInput(format!(
                "snapshot {id} is of format {}; a restore takes format {} to {}",
                snapshot.format,
                RESTORABLE.start(),
                RESTORABLE.end()
            )));
        }
        let before = profile::canonical_json(&tx, account)?;
        let before_hash = encoding::sha256_hex(before.as_bytes());
        let reason = format!("before {RESTORE_ACTION} of {id}");
        let replaced = profile::insert_snapshot(&tx, account, &reason, &before)?;
        put_back(&tx, account, &snapshot)?;
        let after_hash = profile::hash(&tx, account)?;
        let note = format!("snapshot {id}; the profile it replaced is snapshot {replaced}");
        let target = account.audit_target();
        let record = AuditRecord {
            action: RESTORE_ACTION,
            target: Some(&target),
            before_hash: Some(&before_hash),
            after_hash: Some(&after_hash),
            note: Some(&note),
        };
        audit::append(&tx, actor, &record)?;
        tx.commit()?;
        Ok(RestoreReport {
            snapshot: id,
            replaced,
            before_hash,
            after_hash,
        })
    }
}

/// Writes `snapshot`'s rows over `account`'s, in the caller's transaction.
fn put_back(tx: &Connection, account: AccountId, snapshot: &Snapshot) -> Result<()> {
    for table in [
        "characters",
        "inventory",
        "collections",
        "profile_meta",
        "account_entitlements",
        "claims",
        "player_metrics",
        "board_scores",
    ] {
        tx.execute(
            &format!("DELETE FROM {table} WHERE account_id = ?1"),
            [account],
        )?;
    }
    for row in &snapshot.characters {
        let (character, local): (Character, _) = tracked(row)?;
        profile::write_character(tx, account, &character, local)?;
    }
    for row in &snapshot.inventory {
        let (item, local): (InventoryItem, _) = tracked(row)?;
        profile::write_inventory(tx, account, &item, local)?;
    }
    for row in &snapshot.collections {
        let (entry, local): (CollectionEntry, _) = tracked(row)?;
        profile::write_collection(tx, account, &entry, local)?;
    }
    if let Some(row) = &snapshot.profile_meta {
        let (meta, local): (ProfileMeta, _) = tracked(row)?;
        profile::write_meta(tx, account, &meta, local)?;
    }
    // The held items: the snapshot's rows, and every slot it has none in emptied.
    let held = items::load(tx, account)?;
    let emptied: Vec<(u32, u32)> = held
        .iter()
        .map(|row| (row.container, row.slot))
        .filter(|slot| {
            !snapshot
                .items
                .iter()
                .any(|row| (row.container, row.slot) == *slot)
        })
        .collect();
    items::write(tx, account, &snapshot.items, &emptied, ItemSource::Restore)?;
    let now = shop::load(tx, account)?.unwrap_or_default();
    for (currency, was, is) in [
        (Currency::Credits, snapshot.wallet.credits, now.credits),
        (Currency::Cubits, snapshot.wallet.cubits, now.cubits),
    ] {
        if was != is {
            shop::apply(tx, account, (currency, was - is), RESTORE_ACTION, None)?;
        }
    }
    for row in &snapshot.entitlements {
        tx.execute(
            "INSERT INTO account_entitlements (account_id, entitlement, count, ends_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                account,
                row["entitlement"].as_str(),
                row["count"].as_i64(),
                row["ends_at"].as_str()
            ],
        )?;
    }
    for claim in &snapshot.claims {
        claims::insert(tx, account, claim)?;
    }
    for (metric, value) in &snapshot.metrics {
        tx.execute(
            "INSERT INTO player_metrics (account_id, metric, value) VALUES (?1, ?2, ?3)",
            params![account, metric, value],
        )?;
    }
    for (board, ends, score, at) in &snapshot.board_scores {
        tx.execute(
            "INSERT INTO board_scores (board, period_ends, account_id, score, at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![board, ends, account, score, at],
        )?;
    }
    market::restore(tx, account, &snapshot.market_listings)?;
    if let Some(titles) = &snapshot.titles {
        tx.execute("DELETE FROM titles WHERE account_id = ?1", [account])?;
        for (title, favorite, seen, worn, at) in titles {
            tx.execute(
                "INSERT INTO titles (account_id, title, favorite, seen, worn, granted_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![account, title, favorite, seen, worn, at],
            )?;
        }
    }
    if let Some(colours) = &snapshot.name_colours {
        tx.execute("DELETE FROM name_colours WHERE account_id = ?1", [account])?;
        for (colour, expires_at) in colours {
            tx.execute(
                "INSERT INTO name_colours (account_id, colour, expires_at) VALUES (?1, ?2, ?3)",
                params![account, colour, expires_at],
            )?;
        }
    }
    Ok(())
}

impl crate::Claims<'_> {
    /// Stores each `(account, claim)` of `gifts` as [`crate::Claims::add`] does, with one audit row
    /// of `actor`'s saying `note`, in one transaction; returns each claim's `seq`.
    pub fn add_to_many(
        &mut self,
        actor: Actor,
        gifts: &[(AccountId, ClaimRow)],
        note: &str,
    ) -> Result<Vec<i64>> {
        let tx = self.store.conn.transaction()?;
        let seqs = gifts
            .iter()
            .map(|(account, claim)| claims::insert(&tx, *account, claim));
        let seqs = seqs.collect::<Result<Vec<_>>>()?;
        audit::note(&tx, actor, GIFT_ALL_ACTION, "accounts", note)?;
        tx.commit()?;
        Ok(seqs)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use time::OffsetDateTime;

    use super::*;
    use crate::auth::{Admission, CodeKind, NewCode, SignUp, digest};
    use crate::clubs::NewClub;

    /// What a reset of everyone leaves: who may log in and what was said and done about them, the
    /// ledgers, the settings, and the worlds that are no club's.
    const STAYS: [&str; 28] = [
        "account_logins",
        "account_notes",
        "accounts",
        "address_bans",
        "audit_log",
        "auth_codes",
        "auth_settings",
        "auth_tickets",
        "chest_items",
        "chunk_edits",
        "dead_residents",
        "import_staging",
        "item_ledger",
        "kept_sign_ins",
        "lb_state",
        "login_addresses",
        "market_log",
        "placed_objects",
        "profile_snapshots",
        "protected_areas",
        "referrals",
        "sanctions",
        "server_settings",
        "spam_reports",
        "tower_arrivals",
        "trade_log",
        "wallet_ledger",
        "worlds",
    ];
    /// Of a world, gone with a club's.
    const OF_WORLDS: [&str; 3] = ["world_dungeons", "world_garden", "world_terraforms"];

    fn tables(store: &Store) -> BTreeSet<String> {
        let sql =
            "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%'";
        let mut statement = store.conn.prepare(sql).unwrap();
        let names = statement.query_map([], |row| row.get(0)).unwrap();
        names.collect::<rusqlite::Result<_>>().unwrap()
    }

    /// A table that comes with a migration is either emptied by a reset of everyone or left by it:
    /// name it in one of the lists.
    #[test]
    fn a_reset_knows_every_table() {
        let store = Store::open_in_memory().unwrap();
        let shop = ["wallets", "account_entitlements"];
        let known = (profile::PROFILE_TABLES.iter())
            .chain(&SHARED)
            .chain(&shop)
            .chain(&STAYS)
            .chain(&OF_WORLDS)
            .map(|name| (*name).to_owned());
        assert_eq!(tables(&store), known.collect());
    }

    #[test]
    fn everyone_starts_over() {
        let mut store = Store::open_in_memory().unwrap();
        let admin = Actor::Admin { uid: 1, pid: 1 };
        let now = OffsetDateTime::now_utc();
        let hash = "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHQ$aGFzaA";
        let sign_up = |store: &mut Store, name: &str, code: Option<&str>| {
            let admission = Admission {
                open: true,
                invites: true,
                approval: false,
            };
            let new = SignUp {
                login_name: name,
                password_hash: hash,
                code: code.map(digest),
                admission,
            };
            let account = store.auth().sign_up(admin, &new).unwrap().account();
            let named = store.accounts().choose_name(admin, account, name);
            named.unwrap().unwrap();
            account
        };
        let anna = sign_up(&mut store, "Anna", None);
        for (kind, text) in [(CodeKind::Invite, "FRIEND"), (CodeKind::Redeem, "GIFT")] {
            let code = NewCode {
                kind,
                code: digest(text),
                account: None,
                uses: 1,
                expires_at: None,
                note: None,
                inviter: (kind == CodeKind::Invite).then_some(anna),
                claim: (kind == CodeKind::Redeem).then_some(r#"{"template":"tome_flux"}"#),
            };
            store.auth().create_code(admin, &code).unwrap();
        }
        let bert = sign_up(&mut store, "Bert", Some("FRIEND"));
        let claim = ClaimRow {
            id: "00000000-0000-4000-8000-000000000001".into(),
            template: Some("tome_flux".into()),
            ..ClaimRow::default()
        };
        let redeem = |store: &mut Store| {
            let gift = digest("GIFT");
            (store.auth()).redeem(admin, bert, &gift, &claim, now)
        };
        redeem(&mut store).unwrap();
        store.auth().count_referral(bert, now).unwrap();
        for account in [anna, bert] {
            let bag = ItemRow {
                container: 203,
                slot: 1,
                prefab: "item/a".into(),
                count: 5,
                data: None,
            };
            store.items().write(account, &[bag], &[]).unwrap();
            let credits = Currency::Credits;
            store.wallets().grant(admin, account, credits, 100).unwrap();
            store
                .profile()
                .grant_class_local(account, "knight")
                .unwrap();
            let build = store.cornerstones().save(account, 0, None, b"build", None);
            build.unwrap();
            let named = store.cornerstones().set_name(account, 0, Some("Home"));
            named.unwrap();
        }
        store.friends().request(anna, bert, 1).unwrap();
        store.friends().accept(bert, anna, 2).unwrap();
        let club = NewClub {
            name: "Builders".into(),
            kind: 0,
            creator: anna,
            primary: true,
            position: 0,
            joined_at: 1,
            template: 1,
        };
        let world = store.clubs().create(admin, &club).unwrap().club.world;
        let chest = format!(
            "INSERT INTO placed_objects (id, world_id, path, x, y, z, rotation, owner_id, created_at, tilt)
             VALUES (9, {world}, 'placeable/chest', 1, 2, 3, 0, {anna}, '2026-01-01T00:00:00Z', 0);
             INSERT INTO chest_items (object_id, slot, prefab, count) VALUES (9, 0, 'item/a', 1)",
            world = world.0,
            anna = anna.0,
        );
        store.conn.execute_batch(&chest).unwrap();
        let hub = "SELECT count(*) FROM worlds WHERE kind NOT IN ('club', 'vault_club')";
        let number = |store: &Store, sql: &str| -> i64 {
            store.conn.query_row(sql, [], |row| row.get(0)).unwrap()
        };
        let worlds = number(&store, hub);
        store.bench_accounts(1).unwrap();

        let found = Everyone {
            players: 2,
            named: 2,
            clubs: 1,
            builds: 2,
        };
        assert_eq!(store.everyone().unwrap(), found);
        assert_eq!(store.reset_everyone(admin).unwrap(), found);
        let empty = profile::PROFILE_TABLES.iter().chain(&SHARED);
        for table in empty.chain(&["wallets", "account_entitlements", "chest_items"]) {
            let left = number(&store, &format!("SELECT count(*) FROM {table}"));
            assert_eq!(left, 0, "{table}");
        }
        assert_eq!(number(&store, hub), worlds);
        assert_eq!(number(&store, "SELECT count(*) FROM worlds"), worlds);
        assert_eq!(number(&store, "SELECT sum(delta) FROM wallet_ledger"), 0);
        let broken = store.conn.prepare("PRAGMA foreign_key_check").unwrap();
        assert!(!{ broken }.exists([]).unwrap());

        // They log in as before, and choose a name again: each other's too.
        for (login, name) in [("Anna", "Bert"), ("Bert", "Anna")] {
            let login = store.auth().login(login).unwrap().unwrap();
            assert!(login.allowed && login.approved && login.password_hash == hash);
            let account = store.accounts().get(login.account).unwrap().unwrap();
            assert!(account.display_name.is_none() && account.rename_due);
            assert!(store.profile().is_blank(login.account).unwrap());
            let named = store.accounts().choose_name(admin, login.account, name);
            named.unwrap().unwrap();
        }
        assert_eq!(store.auth().referrals_counted(anna).unwrap(), 0);
        assert_eq!(store.auth().count_referral(bert, now).unwrap(), Some(anna));
        redeem(&mut store).unwrap();
        assert!(redeem(&mut store).is_err(), "once each time");
        store.clubs().create(admin, &club).unwrap();

        // An admin can still give one of them the profile that was.
        let kept = store.profile().snapshots(bert).unwrap();
        store.profile().restore(admin, bert, kept[0].id).unwrap();
        assert!(!store.profile().is_blank(bert).unwrap());
    }
}
