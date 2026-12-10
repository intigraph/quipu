//! Durable protocol records and fences. Local intent never vouches for home.
use super::*;

const HOME: &str = "CREATE TABLE IF NOT EXISTS mini_refresh_intents (
    name TEXT PRIMARY KEY, intent TEXT NOT NULL, complete INTEGER NOT NULL CHECK(complete IN (0,1))
);";
const LOCAL: &str = "CREATE TABLE IF NOT EXISTS mini_refresh_fence (
    id INTEGER PRIMARY KEY CHECK(id=1), token TEXT NOT NULL
);";

pub(super) fn marker(mini: &Store) -> Result<Option<String>> {
    if !has_table(mini, "mini_refresh_fence")? {
        return Ok(None);
    }
    Ok(mini
        .conn
        .query_row("SELECT token FROM mini_refresh_fence WHERE id=1", [], |r| {
            r.get(0)
        })
        .optional()?)
}

pub(super) fn fence(mini: &Store, token: &str) -> Result<()> {
    mini.conn.execute_batch(LOCAL)?;
    mini.conn
        .execute("INSERT INTO mini_refresh_fence VALUES(1,?1)", [token])?;
    for table in ["facts", "transactions"] {
        for op in ["INSERT", "UPDATE", "DELETE"] {
            mini.conn.execute_batch(&format!(
                "CREATE TRIGGER mini_refresh_{table}_{op} BEFORE {op} ON {table}
                BEGIN SELECT RAISE(ABORT, 'mini refresh pending: resume refresh'); END;"
            ))?;
        }
    }
    Ok(())
}

pub(super) fn remove_fence(mini: &Store) -> Result<()> {
    for table in ["facts", "transactions"] {
        for op in ["INSERT", "UPDATE", "DELETE"] {
            mini.conn
                .execute_batch(&format!("DROP TRIGGER IF EXISTS mini_refresh_{table}_{op}"))?;
        }
    }
    if has_table(mini, "mini_refresh_fence")? {
        mini.conn.execute("DELETE FROM mini_refresh_fence", [])?;
    }
    Ok(())
}

pub(super) fn thaw(mini: &Store, token: &str) -> Result<()> {
    let tx = Transaction::new_unchecked(&mini.conn, TransactionBehavior::Immediate)?;
    if marker(mini)?.as_deref() != Some(token) {
        return Err(refused(
            Refusal::RefreshPending,
            "local fence differs from retained intent",
        ));
    }
    remove_fence(mini)?;
    tx.commit()?;
    Ok(())
}

pub(super) fn load(home: &Store, name: &str) -> Result<Option<(Intent, bool)>> {
    if !has_table(home, "mini_refresh_intents")? {
        return Ok(None);
    }
    let row: Option<(String, bool)> = home
        .conn
        .query_row(
            "SELECT intent, complete FROM mini_refresh_intents WHERE name=?1",
            [name],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    row.map(|(json, done)| {
        Ok((
            serde_json::from_str(&json).map_err(|e| Error::Serialization(e.to_string()))?,
            done,
        ))
    })
    .transpose()
}

pub(super) fn retain(home: &Store, intent: &Intent) -> Result<()> {
    home.conn.execute_batch(HOME)?;
    home.conn.execute(
        "INSERT INTO mini_refresh_intents VALUES(?1,?2,0)
        ON CONFLICT(name) DO UPDATE SET intent=excluded.intent, complete=0",
        params![
            intent.old.name,
            serde_json::to_string(intent).map_err(|e| Error::Serialization(e.to_string()))?
        ],
    )?;
    Ok(())
}

pub(super) fn admit(
    home: &Store,
    catalog: &crate::graph_catalog::GraphSetCatalog,
    entry: &MiniForkEntry,
) -> Result<()> {
    if home.store_id()? != entry.base.store_id
        || home.log_epoch()? != entry.base.log_epoch
        || entry.base.local_tx < 0
        || entry.base.local_tx > home.latest_tx_id()?
    {
        return Err(refused(
            Refusal::ReforkRequired,
            "home history no longer serves the recorded cut",
        ));
    }
    let groups = catalog.plan_read(
        &entry
            .writable
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
    )?;
    if groups.len() != 1
        || groups[0].owner.store_id != entry.base.store_id
        || groups[0].owner.generation != entry.base.owner_generation
    {
        return Err(refused(
            Refusal::WrongOwner,
            "writable member owner changed",
        ));
    }
    let open: String = home.conn.query_row(
        "SELECT status FROM mini_quipu_forks WHERE name=?1",
        [&entry.name],
        |r| r.get(0),
    )?;
    if open != "open" {
        return Err(refused(Refusal::RetiredFence, "registration retired"));
    }
    Ok(())
}

pub(super) fn validate_intent(
    home: &Store,
    entry: &MiniForkEntry,
    intent: &Intent,
    done: bool,
) -> Result<()> {
    if entry != if done { &intent.next } else { &intent.old }
        || home.log_epoch()? != intent.next.base.log_epoch
    {
        return Err(refused(
            Refusal::RefreshPending,
            "retained intent no longer matches home",
        ));
    }
    Ok(())
}

pub(super) fn finish(home: &Store, intent: &Intent) -> Result<()> {
    let tx = Transaction::new_unchecked(&home.conn, TransactionBehavior::Immediate)?;
    home.ensure_ownership_writable()?;
    let entry = super::super::mini_fork_entry(home, &intent.old.name)?
        .ok_or_else(|| refused(Refusal::WrongOwner, "registration absent"))?;
    let (retained, complete) = load(home, &entry.name)?
        .ok_or_else(|| refused(Refusal::RefreshPending, "home intent absent"))?;
    if retained.receipt != intent.receipt {
        return Err(refused(Refusal::RefreshPending, "home intent replaced"));
    }
    validate_intent(home, &entry, intent, complete)?;
    home.conn.execute(
        "UPDATE mini_quipu_forks SET entry=?1 WHERE name=?2 AND status='open'",
        params![
            serde_json::to_string(&intent.next).map_err(|e| Error::Serialization(e.to_string()))?,
            entry.name
        ],
    )?;
    home.conn.execute(
        "UPDATE mini_refresh_intents SET complete=1 WHERE name=?1",
        [&entry.name],
    )?;
    tx.commit()?;
    Ok(())
}
