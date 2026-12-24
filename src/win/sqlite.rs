//! Reads a database of another program, with the library that is part of Windows. Nothing is ever written to it.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::ptr::{null, null_mut};

const OK: c_int = 0;
const ROW: c_int = 100;
const DONE: c_int = 101;
const READ_ONLY: c_int = 1;
/// How long to wait in ms while the other program is writing.
const PATIENCE: c_int = 200;

type Database = *mut c_void;
type Statement = *mut c_void;

#[link(name = "winsqlite3", kind = "raw-dylib")]
unsafe extern "system" {
    fn sqlite3_open_v2(file: *const c_char, db: *mut Database, flags: c_int, vfs: *const c_char) -> c_int;
    fn sqlite3_close(db: Database) -> c_int;
    fn sqlite3_busy_timeout(db: Database, ms: c_int) -> c_int;
    fn sqlite3_prepare_v2(
        db: Database,
        sql: *const c_char,
        length: c_int,
        statement: *mut Statement,
        rest: *mut *const c_char,
    ) -> c_int;
    fn sqlite3_step(statement: Statement) -> c_int;
    fn sqlite3_column_count(statement: Statement) -> c_int;
    fn sqlite3_column_text(statement: Statement, column: c_int) -> *const c_char;
    fn sqlite3_finalize(statement: Statement) -> c_int;
}

/// All rows with their values as text. `None` when there was any problem, so that nobody takes a part for the
/// whole.
pub fn query(file: &Path, sql: &CStr) -> Option<Vec<Vec<String>>> {
    let file = CString::new(file.to_str()?).ok()?;
    unsafe {
        let mut db = null_mut();
        // even a database that could not be opened has to be closed
        let rows = if sqlite3_open_v2(file.as_ptr(), &mut db, READ_ONLY, null()) == OK {
            sqlite3_busy_timeout(db, PATIENCE);
            rows_of(db, sql)
        } else {
            None
        };
        sqlite3_close(db);
        rows
    }
}

unsafe fn rows_of(db: Database, sql: &CStr) -> Option<Vec<Vec<String>>> {
    unsafe {
        let mut statement = null_mut();
        if sqlite3_prepare_v2(db, sql.as_ptr(), -1, &mut statement, null_mut()) != OK {
            return None;
        }
        let mut rows = vec![];
        let outcome = loop {
            match sqlite3_step(statement) {
                ROW => rows.push((0..sqlite3_column_count(statement)).map(|i| text(statement, i)).collect()),
                outcome => break outcome,
            }
        };
        sqlite3_finalize(statement);
        (outcome == DONE).then_some(rows)
    }
}

/// Empty for NULL.
unsafe fn text(statement: Statement, column: c_int) -> String {
    unsafe {
        let text = sqlite3_column_text(statement, column);
        if text.is_null() { String::new() } else { CStr::from_ptr(text).to_string_lossy().into_owned() }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    #[link(name = "winsqlite3", kind = "raw-dylib")]
    unsafe extern "system" {
        fn sqlite3_exec(
            db: Database,
            sql: *const c_char,
            call: *const c_void,
            with: *mut c_void,
            error: *mut *mut c_char,
        ) -> c_int;
    }

    /// The program that the database belongs to.
    pub struct Owner(Database);

    impl Owner {
        pub fn new(file: &Path) -> Self {
            const WRITE_AND_CREATE: c_int = 2 | 4;
            let file = CString::new(file.to_str().unwrap()).unwrap();
            let mut db = null_mut();
            assert_eq!(unsafe { sqlite3_open_v2(file.as_ptr(), &mut db, WRITE_AND_CREATE, null()) }, OK);
            let owner = Self(db);
            owner.run("pragma journal_mode = wal");
            owner
        }

        pub fn run(&self, sql: &str) {
            let command = CString::new(sql).unwrap();
            let outcome = unsafe { sqlite3_exec(self.0, command.as_ptr(), null(), null_mut(), null_mut()) };
            assert_eq!(outcome, OK, "{sql}");
        }
    }

    impl Drop for Owner {
        fn drop(&mut self) {
            unsafe { sqlite3_close(self.0) };
        }
    }

    #[test]
    fn rows_are_read_while_the_owner_has_the_database_open() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("订单.db");
        let owner = Owner::new(&file);
        owner.run("create table t (a text, b integer); insert into t values ('支付', 7), (null, 0)");
        let expected = [["支付", "7"], ["", "0"]].map(|row| row.map(String::from).to_vec());
        assert_eq!(query(&file, c"select a, b from t"), Some(expected.to_vec()));
        assert_eq!(query(&file, c"select a from t where b = 9"), Some(vec![]));
        // in the middle of a change the state before it counts
        owner.run("begin immediate; delete from t");
        assert_eq!(query(&file, c"select b from t").map(|rows| rows.len()), Some(2));
        owner.run("commit");
        assert_eq!(query(&file, c"select b from t"), Some(vec![]));
    }

    #[test]
    fn whatever_goes_wrong_gives_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.db");
        assert_eq!(query(&file, c"select 1"), None);
        // asking must not have created it
        assert!(!file.exists());
        std::fs::write(&file, "this is no database, but long enough to look at".repeat(40)).unwrap();
        assert_eq!(query(&file, c"select * from t"), None);
        let owner = Owner::new(&dir.path().join("b.db"));
        owner.run("create table t (a text)");
        let file = dir.path().join("b.db");
        for sql in [c"select nothing from t", c"select a from other", c"delete from t"] {
            assert_eq!(query(&file, sql), None, "{sql:?}");
        }
    }
}
