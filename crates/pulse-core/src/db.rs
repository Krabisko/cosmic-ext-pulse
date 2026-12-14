//! SQLite storage with `user_version` migrations.
use crate::history::Check;
use crate::model::{Homelab, Machine, MachineKind};
use rusqlite::{Connection, OptionalExtension, Row, params};
use std::path::Path;
use std::sync::Mutex;

pub type Result<T> = std::result::Result<T, rusqlite::Error>;

const MIGRATIONS: &[&str] = &[
    // 1: machines and homelabs, same columns as the phone's Room v9
    "CREATE TABLE homelabs (
        id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL,
        wol_broadcast TEXT NOT NULL DEFAULT '', wol_port INTEGER NOT NULL DEFAULT 9, relay_host TEXT NOT NULL DEFAULT '',
        relay_user TEXT NOT NULL DEFAULT 'pulsewake', relay_port INTEGER NOT NULL DEFAULT 22, relay_nic TEXT NOT NULL DEFAULT 'vmbr0',
        wake_method TEXT NOT NULL DEFAULT 'AUTO', tile_server_id INTEGER NOT NULL DEFAULT 0);
     INSERT INTO homelabs (id, name) VALUES (1, 'Homelab');
     CREATE TABLE machines (
        id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, host TEXT NOT NULL, kind TEXT NOT NULL,
        check_port INTEGER NOT NULL DEFAULT 0, web_url TEXT NOT NULL DEFAULT '', sort_order INTEGER NOT NULL DEFAULT 0,
        mac TEXT NOT NULL DEFAULT '', ssh_user TEXT NOT NULL DEFAULT '', ssh_port INTEGER NOT NULL DEFAULT 22,
        parent_id INTEGER, alert INTEGER NOT NULL DEFAULT 0, specs TEXT NOT NULL DEFAULT '',
        connector TEXT NOT NULL DEFAULT '', connector_url TEXT NOT NULL DEFAULT '', term_user TEXT NOT NULL DEFAULT '',
        actions INTEGER NOT NULL DEFAULT 0, alt_host TEXT NOT NULL DEFAULT '',
        homelab_id INTEGER NOT NULL DEFAULT 1 REFERENCES homelabs(id) ON DELETE CASCADE);
     CREATE INDEX machines_lab ON machines(homelab_id, sort_order, name);",
    // 2: remembered host keys and certificates (trust on first use)
    "CREATE TABLE pins (kind TEXT NOT NULL, host_port TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY (kind, host_port));",
    // 3: uptime history
    "CREATE TABLE checks (id INTEGER PRIMARY KEY AUTOINCREMENT, machine_id INTEGER NOT NULL REFERENCES machines(id) ON DELETE CASCADE, at INTEGER NOT NULL, up INTEGER NOT NULL);
     CREATE INDEX checks_machine_at ON checks(machine_id, at);",
    // 4: app settings (key/value)
    "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
];

impl std::fmt::Debug for Db {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("Db") }
}

pub struct Db {
    conn: Mutex<Connection>,
}

const M_COLS: &str = "id,name,host,kind,check_port,web_url,sort_order,mac,ssh_user,ssh_port,parent_id,alert,specs,connector,connector_url,term_user,actions,alt_host,homelab_id";

fn machine_from(r: &Row) -> Result<Machine> {
    Ok(Machine {
        id: r.get(0)?, name: r.get(1)?, host: r.get(2)?, kind: MachineKind::from_name(&r.get::<_, String>(3)?),
        check_port: r.get(4)?, web_url: r.get(5)?, sort_order: r.get(6)?, mac: r.get(7)?, ssh_user: r.get(8)?,
        ssh_port: r.get(9)?, parent_id: r.get(10)?, alert: r.get(11)?, specs: r.get(12)?, connector: r.get(13)?,
        connector_url: r.get(14)?, term_user: r.get(15)?, actions: r.get(16)?, alt_host: r.get(17)?, homelab_id: r.get(18)?,
    })
}

fn lab_from(r: &Row) -> Result<Homelab> {
    Ok(Homelab {
        id: r.get(0)?, name: r.get(1)?, wol_broadcast: r.get(2)?, wol_port: r.get(3)?, relay_host: r.get(4)?,
        relay_user: r.get(5)?, relay_port: r.get(6)?, relay_nic: r.get(7)?, wake_method: r.get(8)?, tile_server_id: r.get(9)?,
    })
}

impl Db {
    pub fn open(path: &Path) -> Result<Db> {
        Self::init(Connection::open(path)?)
    }

    pub fn open_memory() -> Result<Db> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Db> {
        conn.pragma_update(None, "foreign_keys", true)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let db = Db { conn: Mutex::new(conn) };
        db.migrate()?;
        Ok(db)
    }

    fn migrate(&self) -> Result<()> {
        let mut c = self.conn.lock().unwrap();
        let v = c.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? as usize;
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(v) {
            let tx = c.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", (i + 1) as i64)?;
            tx.commit()?;
        }
        Ok(())
    }

    pub(crate) fn with<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        f(&self.conn.lock().unwrap())
    }

    pub fn homelabs(&self) -> Result<Vec<Homelab>> {
        self.with(|c| {
            let mut s = c.prepare("SELECT id,name,wol_broadcast,wol_port,relay_host,relay_user,relay_port,relay_nic,wake_method,tile_server_id FROM homelabs ORDER BY id")?;
            s.query_map([], lab_from)?.collect()
        })
    }

    /// Inserts when `id == 0`, else updates. Returns the id.
    pub fn put_homelab(&self, h: &Homelab) -> Result<i64> {
        self.with(|c| {
            let p = params![h.name, h.wol_broadcast, h.wol_port, h.relay_host, h.relay_user, h.relay_port, h.relay_nic, h.wake_method, h.tile_server_id];
            if h.id == 0 {
                c.execute("INSERT INTO homelabs (name,wol_broadcast,wol_port,relay_host,relay_user,relay_port,relay_nic,wake_method,tile_server_id) VALUES (?,?,?,?,?,?,?,?,?)", p)?;
                Ok(c.last_insert_rowid())
            } else {
                c.execute("INSERT INTO homelabs (id,name,wol_broadcast,wol_port,relay_host,relay_user,relay_port,relay_nic,wake_method,tile_server_id) VALUES (?10,?1,?2,?3,?4,?5,?6,?7,?8,?9)
                    ON CONFLICT(id) DO UPDATE SET name=?1,wol_broadcast=?2,wol_port=?3,relay_host=?4,relay_user=?5,relay_port=?6,relay_nic=?7,wake_method=?8,tile_server_id=?9",
                    params![h.name, h.wol_broadcast, h.wol_port, h.relay_host, h.relay_user, h.relay_port, h.relay_nic, h.wake_method, h.tile_server_id, h.id])?;
                Ok(h.id)
            }
        })
    }

    /// Deletes the homelab and, by cascade, its machines.
    pub fn delete_homelab(&self, id: i64) -> Result<()> {
        self.with(|c| c.execute("DELETE FROM homelabs WHERE id=?", [id]).map(|_| ()))
    }

    pub fn machines_in(&self, lab: i64) -> Result<Vec<Machine>> {
        self.with(|c| {
            let mut s = c.prepare(&format!("SELECT {M_COLS} FROM machines WHERE homelab_id=? ORDER BY sort_order, name"))?;
            s.query_map([lab], machine_from)?.collect()
        })
    }

    pub fn all_machines(&self) -> Result<Vec<Machine>> {
        self.with(|c| {
            let mut s = c.prepare(&format!("SELECT {M_COLS} FROM machines ORDER BY sort_order, name"))?;
            s.query_map([], machine_from)?.collect()
        })
    }

    pub fn machine(&self, id: i64) -> Result<Option<Machine>> {
        self.with(|c| c.query_row(&format!("SELECT {M_COLS} FROM machines WHERE id=?"), [id], machine_from).optional())
    }

    /// Inserts when `id == 0`, else updates (inserting when that id is absent, as a restore needs). Returns the id.
    pub fn put_machine(&self, m: &Machine) -> Result<i64> {
        self.with(|c| {
            let kind = m.kind.name();
            if m.id == 0 {
                c.execute("INSERT INTO machines (name,host,kind,check_port,web_url,sort_order,mac,ssh_user,ssh_port,parent_id,alert,specs,connector,connector_url,term_user,actions,alt_host,homelab_id) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                    params![m.name, m.host, kind, m.check_port, m.web_url, m.sort_order, m.mac, m.ssh_user, m.ssh_port, m.parent_id, m.alert, m.specs, m.connector, m.connector_url, m.term_user, m.actions, m.alt_host, m.homelab_id])?;
                Ok(c.last_insert_rowid())
            } else {
                c.execute(&format!("INSERT INTO machines ({M_COLS}) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)
                    ON CONFLICT(id) DO UPDATE SET name=excluded.name,host=excluded.host,kind=excluded.kind,check_port=excluded.check_port,web_url=excluded.web_url,sort_order=excluded.sort_order,mac=excluded.mac,ssh_user=excluded.ssh_user,ssh_port=excluded.ssh_port,parent_id=excluded.parent_id,alert=excluded.alert,specs=excluded.specs,connector=excluded.connector,connector_url=excluded.connector_url,term_user=excluded.term_user,actions=excluded.actions,alt_host=excluded.alt_host,homelab_id=excluded.homelab_id"),
                    params![m.id, m.name, m.host, kind, m.check_port, m.web_url, m.sort_order, m.mac, m.ssh_user, m.ssh_port, m.parent_id, m.alert, m.specs, m.connector, m.connector_url, m.term_user, m.actions, m.alt_host, m.homelab_id])?;
                Ok(m.id)
            }
        })
    }

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        self.with(|c| c.query_row("SELECT value FROM settings WHERE key=?", [key], |r| r.get(0)).optional())
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.with(|c| c.execute("INSERT INTO settings (key,value) VALUES (?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [key, value]).map(|_| ()))
    }

    pub fn homelab(&self, id: i64) -> Result<Option<Homelab>> {
        Ok(self.homelabs()?.into_iter().find(|h| h.id == id))
    }

    /// Fills the specs line from the machine's own report, only when it is still blank.
    pub fn set_specs_if_blank(&self, id: i64, specs: &str) -> Result<()> {
        self.with(|c| c.execute("UPDATE machines SET specs=? WHERE id=? AND specs=''", params![specs, id]).map(|_| ()))
    }

    pub fn insert_check(&self, machine: i64, at: i64, up: bool) -> Result<()> {
        self.with(|c| c.execute("INSERT INTO checks (machine_id,at,up) VALUES (?,?,?)", params![machine, at, up]).map(|_| ()))
    }

    pub fn last_check(&self, machine: i64) -> Result<Option<Check>> {
        self.with(|c| c.query_row("SELECT at,up FROM checks WHERE machine_id=? ORDER BY at DESC, id DESC LIMIT 1", [machine], |r| Ok(Check { at: r.get(0)?, up: r.get(1)? })).optional())
    }

    /// Samples since `since` (ms), oldest first.
    pub fn checks_since(&self, machine: i64, since: i64) -> Result<Vec<Check>> {
        self.with(|c| {
            let mut s = c.prepare("SELECT at,up FROM checks WHERE machine_id=? AND at>=? ORDER BY at, id")?;
            s.query_map(params![machine, since], |r| Ok(Check { at: r.get(0)?, up: r.get(1)? }))?.collect()
        })
    }

    pub fn prune_checks(&self, before: i64) -> Result<()> {
        self.with(|c| c.execute("DELETE FROM checks WHERE at<?", [before]).map(|_| ()))
    }

    pub fn delete_checks_for(&self, machine: i64) -> Result<()> {
        self.with(|c| c.execute("DELETE FROM checks WHERE machine_id=?", [machine]).map(|_| ()))
    }

    pub fn pin_get(&self, kind: &str, host_port: &str) -> Result<Option<String>> {
        self.with(|c| c.query_row("SELECT value FROM pins WHERE kind=? AND host_port=?", [kind, host_port], |r| r.get(0)).optional())
    }

    pub fn pin_put(&self, kind: &str, host_port: &str, value: &str) -> Result<()> {
        self.with(|c| c.execute("INSERT INTO pins (kind,host_port,value) VALUES (?,?,?) ON CONFLICT(kind,host_port) DO UPDATE SET value=excluded.value", [kind, host_port, value]).map(|_| ()))
    }

    pub fn pin_delete(&self, kind: &str, host_port: &str) -> Result<()> {
        self.with(|c| c.execute("DELETE FROM pins WHERE kind=? AND host_port=?", [kind, host_port]).map(|_| ()))
    }

    pub fn delete_machine(&self, id: i64) -> Result<()> {
        self.with(|c| c.execute("DELETE FROM machines WHERE id=?", [id]).map(|_| ()))
    }
}
