use super::*;

fn db_connection_dir() -> Result<PathBuf, String> {
    let dir = state_root()?.join("db").join("connections");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

fn sqlite_path_for_target(target: &str) -> Result<PathBuf, String> {
    if let Some(path) = target.strip_prefix("sqlite://") {
        let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
        let p = Path::new(path);
        let full = if p.is_absolute() {
            p.to_path_buf()
        } else {
            cwd.join(p)
        };
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        return Ok(full);
    }
    if let Some(name) = target.strip_prefix("kv://") {
        let root = state_root()?.join("db").join("kv");
        std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let digest = format!("{:x}", Sha256::digest(name.as_bytes()));
        return Ok(root.join(format!("{digest}.sqlite")));
    }
    Err(format!(
        "unsupported db target `{target}` (expected sqlite:// or kv://)"
    ))
}

pub(super) fn db_connect(payload: &Term) -> Result<Term, String> {
    let target = req_string(payload, ":target")?;
    let sqlite_path = sqlite_path_for_target(&target)?;
    let id_digest = format!(
        "{:x}",
        Sha256::digest(sqlite_path.to_string_lossy().as_bytes())
    );
    let connection_id = format!("db-{}", &id_digest[..12]);
    let conn_dir = db_connection_dir()?;
    std::fs::write(
        conn_dir.join(format!("{connection_id}.path")),
        format!("{}\n", sqlite_path.to_string_lossy()),
    )
    .map_err(|e| e.to_string())?;
    let conn = rusqlite::Connection::open(&sqlite_path).map_err(|e| e.to_string())?;
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")
        .map_err(|e| e.to_string())?;
    Ok(ok_term(vec![
        (":connection-id", Term::Str(connection_id)),
        (":target", Term::Str(target)),
    ]))
}

fn sqlite_path_for_connection(connection_id: &str) -> Result<PathBuf, String> {
    let conn_dir = db_connection_dir()?;
    let path = conn_dir.join(format!("{connection_id}.path"));
    let src = std::fs::read_to_string(&path)
        .map_err(|e| format!("load connection `{connection_id}`: {e}"))?;
    Ok(PathBuf::from(src.trim()))
}

pub(super) fn db_tx_begin(payload: &Term) -> Result<Term, String> {
    let connection_id = req_string(payload, ":connection-id")?;
    let _ = sqlite_path_for_connection(&connection_id)?;
    let tx_id = format!("tx-{}", next_counter("db_tx")?);
    let tx_dir = state_root()?.join("db").join("tx");
    std::fs::create_dir_all(&tx_dir).map_err(|e| e.to_string())?;
    std::fs::write(tx_dir.join(format!("{tx_id}.connection")), connection_id)
        .map_err(|e| e.to_string())?;
    Ok(ok_term(vec![(":tx-id", Term::Str(tx_id))]))
}

pub(super) fn db_tx_finish(op: &str, payload: &Term) -> Result<Term, String> {
    let tx_id = req_string(payload, ":tx-id")?;
    let tx_path = state_root()?
        .join("db")
        .join("tx")
        .join(format!("{tx_id}.connection"));
    if tx_path.is_file() {
        let _ = std::fs::remove_file(tx_path);
    }
    let field = if op == "io/db::tx-commit" {
        ":committed"
    } else {
        ":rolled-back"
    };
    Ok(ok_term(vec![(field, Term::Bool(true))]))
}

pub(super) fn db_query(payload: &Term) -> Result<Term, String> {
    let connection_id = req_string(payload, ":connection-id")?;
    let query = req_string(payload, ":query")?;
    let sqlite_path = sqlite_path_for_connection(&connection_id)?;
    let conn = rusqlite::Connection::open(sqlite_path).map_err(|e| e.to_string())?;
    let mut stmt = conn.prepare(&query).map_err(|e| e.to_string())?;
    let col_count = stmt.column_count();
    let col_names = (0..col_count)
        .map(|idx| {
            stmt.column_name(idx)
                .unwrap_or("col")
                .replace(|c: char| !c.is_ascii_alphanumeric(), "_")
        })
        .collect::<Vec<_>>();
    let mut rows_out = Vec::new();
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let mut mm = BTreeMap::new();
        for (idx, col_name) in col_names.iter().enumerate().take(col_count) {
            let key = format!(":{}", col_name);
            let value = match row.get_ref(idx).map_err(|e| e.to_string())? {
                rusqlite::types::ValueRef::Null => Term::Nil,
                rusqlite::types::ValueRef::Integer(v) => Term::Int(v.into()),
                rusqlite::types::ValueRef::Real(v) => Term::Str(v.to_string()),
                rusqlite::types::ValueRef::Text(v) => {
                    Term::Str(String::from_utf8_lossy(v).to_string())
                }
                rusqlite::types::ValueRef::Blob(v) => Term::Bytes(v.to_vec().into()),
            };
            mm.insert(map_key(&key), value);
        }
        rows_out.push(Term::Map(mm));
    }
    Ok(ok_term(vec![
        (":rows", Term::Vector(rows_out.clone())),
        (":row-count", Term::Int((rows_out.len() as i64).into())),
    ]))
}

pub(super) fn db_exec(payload: &Term) -> Result<Term, String> {
    let connection_id = req_string(payload, ":connection-id")?;
    let statement = req_string(payload, ":statement")?;
    let sqlite_path = sqlite_path_for_connection(&connection_id)?;
    let conn = rusqlite::Connection::open(sqlite_path).map_err(|e| e.to_string())?;
    let affected = conn.execute(&statement, []).map_err(|e| e.to_string())?;
    Ok(ok_term(vec![(
        ":affected-rows",
        Term::Int((affected as i64).into()),
    )]))
}

fn kv_store_dir() -> Result<PathBuf, String> {
    let dir = state_root()?.join("db").join("kvstore");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

fn kv_store_path(store_id: &str) -> Result<PathBuf, String> {
    let store_dir = kv_store_dir()?;
    let marker = store_dir.join(format!("{store_id}.sqlite.path"));
    let src = std::fs::read_to_string(&marker).map_err(|e| e.to_string())?;
    Ok(PathBuf::from(src.trim()))
}

fn ensure_kv_schema(conn: &rusqlite::Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS kv (
             k TEXT PRIMARY KEY NOT NULL,
             v BLOB NOT NULL
         );",
    )
    .map_err(|e| e.to_string())
}

pub(super) fn db_kv_open(payload: &Term) -> Result<Term, String> {
    let target = req_string(payload, ":target")?;
    let sqlite_path = sqlite_path_for_target(&target)?;
    let conn = rusqlite::Connection::open(&sqlite_path).map_err(|e| e.to_string())?;
    ensure_kv_schema(&conn)?;
    let digest = format!("{:x}", Sha256::digest(target.as_bytes()));
    let store_id = format!("kv-{}", &digest[..12]);
    let store_dir = kv_store_dir()?;
    std::fs::write(
        store_dir.join(format!("{store_id}.sqlite.path")),
        format!("{}\n", sqlite_path.to_string_lossy()),
    )
    .map_err(|e| e.to_string())?;
    Ok(ok_term(vec![(":store-id", Term::Str(store_id))]))
}

pub(super) fn db_kv_get(payload: &Term) -> Result<Term, String> {
    let store_id = req_string(payload, ":store-id")?;
    let key = req_string(payload, ":key")?;
    let sqlite_path = kv_store_path(&store_id)?;
    let conn = rusqlite::Connection::open(sqlite_path).map_err(|e| e.to_string())?;
    ensure_kv_schema(&conn)?;
    let mut stmt = conn
        .prepare("SELECT v FROM kv WHERE k = ?1")
        .map_err(|e| e.to_string())?;
    let mut rows = stmt.query([key.clone()]).map_err(|e| e.to_string())?;
    if let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let value: Vec<u8> = row.get(0).map_err(|e| e.to_string())?;
        let value_term = match String::from_utf8(value.clone()) {
            Ok(s) => Term::Str(s),
            Err(_) => Term::Bytes(value.into()),
        };
        return Ok(ok_term(vec![
            (":found", Term::Bool(true)),
            (":value", value_term),
        ]));
    }
    Ok(ok_term(vec![(":found", Term::Bool(false))]))
}

pub(super) fn db_kv_put(payload: &Term) -> Result<Term, String> {
    let store_id = req_string(payload, ":store-id")?;
    let key = req_string(payload, ":key")?;
    let value = req_bytes(payload, ":value")?;
    let sqlite_path = kv_store_path(&store_id)?;
    let conn = rusqlite::Connection::open(sqlite_path).map_err(|e| e.to_string())?;
    ensure_kv_schema(&conn)?;
    conn.execute(
        "INSERT INTO kv(k,v) VALUES(?1, ?2) ON CONFLICT(k) DO UPDATE SET v=excluded.v",
        rusqlite::params![key, value],
    )
    .map_err(|e| e.to_string())?;
    Ok(ok_term(vec![(":written", Term::Bool(true))]))
}

pub(super) fn db_kv_delete(payload: &Term) -> Result<Term, String> {
    let store_id = req_string(payload, ":store-id")?;
    let key = req_string(payload, ":key")?;
    let sqlite_path = kv_store_path(&store_id)?;
    let conn = rusqlite::Connection::open(sqlite_path).map_err(|e| e.to_string())?;
    ensure_kv_schema(&conn)?;
    conn.execute("DELETE FROM kv WHERE k = ?1", [key])
        .map_err(|e| e.to_string())?;
    Ok(ok_term(vec![(":deleted", Term::Bool(true))]))
}
