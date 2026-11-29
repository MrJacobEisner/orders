//! Minimal MongoDB wire-protocol client.
//!
//! The official `mongodb` crate (2.x/3.x) requires MongoDB >= 3.6/4.0 (it
//! only speaks OP_MSG), but the Sock Shop stack runs `mongo:3.4`. This client
//! negotiates per connection: legacy OP_QUERY commands on `<db>.$cmd` for
//! servers with maxWireVersion < 6 (MongoDB <= 3.4) and OP_MSG otherwise, so
//! it works from 3.2 through current releases. Only the handful of commands
//! the service needs are exposed; authentication and replica-set discovery
//! are not supported.

use bson::{doc, Bson, Document};
use std::fmt;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Semaphore;
use tokio::time::timeout;

const OP_REPLY: i32 = 1;
const OP_QUERY: i32 = 2004;
const OP_MSG: i32 = 2013;
const MIN_OP_MSG_WIRE_VERSION: i64 = 6;
const MAX_MESSAGE_SIZE: usize = 48 * 1000 * 1000;
const MAX_CONNECTIONS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Io,
    Timeout,
    Protocol,
    Server,
    Config,
}

#[derive(Debug, Clone)]
pub struct MongoError {
    pub kind: ErrorKind,
    pub code: Option<i32>,
    pub message: String,
}

impl MongoError {
    fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        MongoError { kind, code: None, message: message.into() }
    }
}

impl fmt::Display for MongoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.code {
            Some(code) => write!(f, "mongo {:?} error {code}: {}", self.kind, self.message),
            None => write!(f, "mongo {:?} error: {}", self.kind, self.message),
        }
    }
}

impl std::error::Error for MongoError {}

impl From<std::io::Error> for MongoError {
    fn from(e: std::io::Error) -> Self {
        MongoError::new(ErrorKind::Io, e.to_string())
    }
}

impl From<bson::ser::Error> for MongoError {
    fn from(e: bson::ser::Error) -> Self {
        MongoError::new(ErrorKind::Protocol, e.to_string())
    }
}

impl From<bson::de::Error> for MongoError {
    fn from(e: bson::de::Error) -> Self {
        MongoError::new(ErrorKind::Protocol, e.to_string())
    }
}

struct Connection {
    stream: TcpStream,
    op_msg: bool,
}

pub struct MongoClient {
    address: String,
    database: String,
    pool: Mutex<Vec<Connection>>,
    permits: Semaphore,
    request_id: AtomicI32,
    connect_timeout: Duration,
    op_timeout: Duration,
    max_wire_version: AtomicI32,
}

/// Parses `mongodb://host[:port][,...]/[database][?options]` into
/// `(host:port, database)`. Only the first host is used.
pub fn parse_uri(uri: &str) -> Result<(String, String), MongoError> {
    let rest = uri
        .strip_prefix("mongodb://")
        .ok_or_else(|| MongoError::new(ErrorKind::Config, format!("unsupported MongoDB URI: {uri}")))?;
    let (hosts, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i + 1..]),
        None => (rest.split('?').next().unwrap_or(""), ""),
    };
    if hosts.contains('@') {
        return Err(MongoError::new(
            ErrorKind::Config,
            "MongoDB authentication is not supported by this client",
        ));
    }
    let host = hosts.split(',').next().unwrap_or("").trim();
    if host.is_empty() {
        return Err(MongoError::new(ErrorKind::Config, format!("no host in MongoDB URI: {uri}")));
    }
    let has_port = if host.starts_with('[') {
        host.contains("]:")
    } else {
        host.contains(':')
    };
    let address = if has_port { host.to_string() } else { format!("{host}:27017") };
    let database = path.split('?').next().unwrap_or("").to_string();
    let database = if database.is_empty() { "data".to_string() } else { database };
    Ok((address, database))
}

fn as_i64(b: &Bson) -> Option<i64> {
    match b {
        Bson::Int32(v) => Some(*v as i64),
        Bson::Int64(v) => Some(*v),
        Bson::Double(v) => Some(*v as i64),
        _ => None,
    }
}

fn check_reply(reply: Document) -> Result<Document, MongoError> {
    if let Some(Bson::String(err)) = reply.get("$err") {
        let mut e = MongoError::new(ErrorKind::Server, err.clone());
        e.code = reply.get("code").and_then(as_i64).map(|c| c as i32);
        return Err(e);
    }
    let ok = match reply.get("ok") {
        Some(Bson::Double(v)) => *v == 1.0,
        Some(b) => as_i64(b) == Some(1),
        None => false,
    };
    if !ok {
        let mut e = MongoError::new(
            ErrorKind::Server,
            reply.get_str("errmsg").unwrap_or("command failed").to_string(),
        );
        e.code = reply.get("code").and_then(as_i64).map(|c| c as i32);
        return Err(e);
    }
    if let Ok(errors) = reply.get_array("writeErrors") {
        if let Some(Bson::Document(first)) = errors.first() {
            let mut e = MongoError::new(
                ErrorKind::Server,
                first.get_str("errmsg").unwrap_or("write error").to_string(),
            );
            e.code = first.get("code").and_then(as_i64).map(|c| c as i32);
            return Err(e);
        }
    }
    if let Ok(wce) = reply.get_document("writeConcernError") {
        return Err(MongoError::new(
            ErrorKind::Server,
            wce.get_str("errmsg").unwrap_or("write concern error").to_string(),
        ));
    }
    Ok(reply)
}

fn read_i32(buf: &[u8], at: usize) -> Result<i32, MongoError> {
    buf.get(at..at + 4)
        .map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or_else(|| MongoError::new(ErrorKind::Protocol, "truncated message"))
}

fn parse_op_reply(body: &[u8]) -> Result<Document, MongoError> {
    // responseFlags(4) cursorID(8) startingFrom(4) numberReturned(4) documents
    if read_i32(body, 16)? < 1 {
        return Err(MongoError::new(ErrorKind::Protocol, "OP_REPLY without document"));
    }
    Ok(Document::from_reader(&body[20..])?)
}

fn parse_op_msg(body: &[u8]) -> Result<Document, MongoError> {
    let flags = read_i32(body, 0)? as u32;
    let end = if flags & 1 == 1 { body.len().saturating_sub(4) } else { body.len() };
    let mut pos = 4;
    while pos < end {
        let kind = body[pos];
        pos += 1;
        match kind {
            0 => return Ok(Document::from_reader(&body[pos..end])?),
            1 => pos += read_i32(body, pos)?.max(4) as usize,
            _ => break,
        }
    }
    Err(MongoError::new(ErrorKind::Protocol, "OP_MSG reply without body section"))
}

impl MongoClient {
    pub fn from_uri(uri: &str, timeout: Duration) -> Result<Self, MongoError> {
        let (address, database) = parse_uri(uri)?;
        Ok(Self::new(address, database, timeout))
    }

    /// `timeout` bounds connecting (like Java's serverSelectionTimeout) and
    /// each command round trip.
    pub fn new(address: String, database: String, timeout: Duration) -> Self {
        MongoClient {
            address,
            database,
            pool: Mutex::new(Vec::new()),
            permits: Semaphore::new(MAX_CONNECTIONS),
            request_id: AtomicI32::new(1),
            connect_timeout: timeout,
            op_timeout: timeout,
            max_wire_version: AtomicI32::new(-1),
        }
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn database(&self) -> &str {
        &self.database
    }

    /// maxWireVersion reported by the server, -1 before the first connection.
    pub fn max_wire_version(&self) -> i32 {
        self.max_wire_version.load(Ordering::Relaxed)
    }

    /// Runs a command against the configured database.
    pub async fn run_command(&self, cmd: Document) -> Result<Document, MongoError> {
        let db = self.database.clone();
        self.command_on(&db, cmd).await
    }

    pub async fn command_on(&self, db: &str, cmd: Document) -> Result<Document, MongoError> {
        let _permit = self
            .permits
            .acquire()
            .await
            .map_err(|_| MongoError::new(ErrorKind::Io, "connection pool closed"))?;
        let pooled = self.pool.lock().expect("pool lock").pop();
        let reply = match pooled {
            Some(mut conn) => match self.exchange(&mut conn, db, &cmd).await {
                Ok(reply) => {
                    self.release(conn);
                    reply
                }
                // A pooled socket may have been closed by the server; retry
                // once on a fresh connection.
                Err(e) if e.kind == ErrorKind::Io => {
                    tracing::debug!("retrying on new connection after: {e}");
                    self.exchange_new(db, &cmd).await?
                }
                Err(e) => return Err(e),
            },
            None => self.exchange_new(db, &cmd).await?,
        };
        check_reply(reply)
    }

    async fn exchange_new(&self, db: &str, cmd: &Document) -> Result<Document, MongoError> {
        let mut conn = self.connect().await?;
        let reply = self.exchange(&mut conn, db, cmd).await?;
        self.release(conn);
        Ok(reply)
    }

    fn release(&self, conn: Connection) {
        self.pool.lock().expect("pool lock").push(conn);
    }

    async fn connect(&self) -> Result<Connection, MongoError> {
        let stream = timeout(self.connect_timeout, TcpStream::connect(&self.address))
            .await
            .map_err(|_| {
                MongoError::new(ErrorKind::Timeout, format!("timed out connecting to {}", self.address))
            })??;
        let _ = stream.set_nodelay(true);
        let mut conn = Connection { stream, op_msg: false };
        // The handshake is always legacy OP_QUERY: every server version
        // (including 6.0+, which dropped OP_QUERY for other commands) accepts it.
        let hello = doc! {
            "isMaster": 1,
            "client": {
                "driver": { "name": "sockshop-orders-rs", "version": env!("CARGO_PKG_VERSION") },
                "os": { "type": std::env::consts::OS },
                "application": { "name": "orders" },
            },
        };
        let reply = check_reply(self.exchange(&mut conn, "admin", &hello).await?)?;
        let max_wire = reply.get("maxWireVersion").and_then(as_i64).unwrap_or(0);
        self.max_wire_version.store(max_wire as i32, Ordering::Relaxed);
        conn.op_msg = max_wire >= MIN_OP_MSG_WIRE_VERSION;
        Ok(conn)
    }

    async fn exchange(&self, conn: &mut Connection, db: &str, cmd: &Document) -> Result<Document, MongoError> {
        timeout(self.op_timeout, self.roundtrip(conn, db, cmd))
            .await
            .map_err(|_| MongoError::new(ErrorKind::Timeout, "timed out waiting for MongoDB reply"))?
    }

    async fn roundtrip(&self, conn: &mut Connection, db: &str, cmd: &Document) -> Result<Document, MongoError> {
        let request_id = self.request_id.fetch_add(1, Ordering::Relaxed);
        let mut msg = Vec::with_capacity(512);
        msg.extend_from_slice(&[0u8; 16]);
        let opcode = if conn.op_msg {
            msg.extend_from_slice(&0u32.to_le_bytes());
            msg.push(0);
            let mut body = cmd.clone();
            body.insert("$db", db);
            body.to_writer(&mut msg)?;
            OP_MSG
        } else {
            msg.extend_from_slice(&0i32.to_le_bytes());
            msg.extend_from_slice(db.as_bytes());
            msg.extend_from_slice(b".$cmd\0");
            msg.extend_from_slice(&0i32.to_le_bytes());
            msg.extend_from_slice(&(-1i32).to_le_bytes());
            cmd.to_writer(&mut msg)?;
            OP_QUERY
        };
        let len = msg.len() as i32;
        msg[0..4].copy_from_slice(&len.to_le_bytes());
        msg[4..8].copy_from_slice(&request_id.to_le_bytes());
        msg[12..16].copy_from_slice(&opcode.to_le_bytes());
        conn.stream.write_all(&msg).await?;

        let mut header = [0u8; 16];
        conn.stream.read_exact(&mut header).await?;
        let len = read_i32(&header, 0)? as usize;
        let response_to = read_i32(&header, 8)?;
        let op = read_i32(&header, 12)?;
        if !(16..=MAX_MESSAGE_SIZE).contains(&len) {
            return Err(MongoError::new(ErrorKind::Protocol, format!("invalid message length {len}")));
        }
        let mut body = vec![0u8; len - 16];
        conn.stream.read_exact(&mut body).await?;
        if response_to != request_id {
            return Err(MongoError::new(ErrorKind::Protocol, "reply does not match request"));
        }
        match op {
            OP_MSG => parse_op_msg(&body),
            OP_REPLY => parse_op_reply(&body),
            other => Err(MongoError::new(ErrorKind::Protocol, format!("unexpected opcode {other}"))),
        }
    }

    // -- commands ----------------------------------------------------------

    pub async fn ping(&self) -> Result<Document, MongoError> {
        self.run_command(doc! { "buildInfo": 1 }).await
    }

    pub async fn insert_one(&self, collection: &str, document: Document) -> Result<(), MongoError> {
        self.run_command(doc! { "insert": collection, "documents": [document], "ordered": true })
            .await
            .map(|_| ())
    }

    pub async fn count(&self, collection: &str, filter: Document) -> Result<u64, MongoError> {
        let reply = self.run_command(doc! { "count": collection, "query": filter }).await?;
        Ok(reply.get("n").and_then(as_i64).unwrap_or(0).max(0) as u64)
    }

    pub async fn delete_one(&self, collection: &str, filter: Document) -> Result<u64, MongoError> {
        let reply = self
            .run_command(doc! { "delete": collection, "deletes": [{ "q": filter, "limit": 1 }] })
            .await?;
        Ok(reply.get("n").and_then(as_i64).unwrap_or(0).max(0) as u64)
    }

    pub async fn drop_collection(&self, collection: &str) -> Result<(), MongoError> {
        match self.run_command(doc! { "drop": collection }).await {
            Ok(_) => Ok(()),
            // NamespaceNotFound
            Err(e) if e.code == Some(26) || e.message.contains("ns not found") => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// `find` with cursor iteration (`getMore`) until exhausted.
    pub async fn find(
        &self,
        collection: &str,
        filter: Document,
        sort: Option<Document>,
        skip: u64,
        limit: Option<u64>,
    ) -> Result<Vec<Document>, MongoError> {
        let mut cmd = doc! { "find": collection, "filter": filter };
        if let Some(sort) = sort.filter(|s| !s.is_empty()) {
            cmd.insert("sort", sort);
        }
        if skip > 0 {
            cmd.insert("skip", skip.min(i64::MAX as u64) as i64);
        }
        if let Some(limit) = limit.filter(|l| *l > 0) {
            let limit = limit.min(i32::MAX as u64) as i64;
            cmd.insert("limit", limit);
            cmd.insert("batchSize", limit);
        }
        let reply = self.run_command(cmd).await?;
        let cursor = reply
            .get_document("cursor")
            .map_err(|_| MongoError::new(ErrorKind::Protocol, "find reply without cursor"))?;
        let mut docs = batch(cursor, "firstBatch");
        let mut cursor_id = cursor.get("id").and_then(as_i64).unwrap_or(0);
        while cursor_id != 0 {
            let reply = self
                .run_command(doc! { "getMore": cursor_id, "collection": collection, "batchSize": 1000 })
                .await?;
            let cursor = reply
                .get_document("cursor")
                .map_err(|_| MongoError::new(ErrorKind::Protocol, "getMore reply without cursor"))?;
            docs.extend(batch(cursor, "nextBatch"));
            cursor_id = cursor.get("id").and_then(as_i64).unwrap_or(0);
        }
        Ok(docs)
    }
}

fn batch(cursor: &Document, key: &str) -> Vec<Document> {
    cursor
        .get_array(key)
        .map(|a| {
            a.iter()
                .filter_map(|b| match b {
                    Bson::Document(d) => Some(d.clone()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_uris() {
        assert_eq!(
            parse_uri("mongodb://orders-db:27017/data").unwrap(),
            ("orders-db:27017".into(), "data".into())
        );
        assert_eq!(parse_uri("mongodb://db").unwrap(), ("db:27017".into(), "data".into()));
        assert_eq!(
            parse_uri("mongodb://a:1,b:2/x?w=1").unwrap(),
            ("a:1".into(), "x".into())
        );
        assert!(parse_uri("mongodb://u:p@db/data").is_err());
        assert!(parse_uri("http://db").is_err());
    }

    #[test]
    fn reply_errors() {
        assert!(check_reply(doc! { "ok": 1.0 }).is_ok());
        let e = check_reply(doc! { "ok": 0.0, "errmsg": "boom", "code": 2 }).unwrap_err();
        assert_eq!((e.code, e.message.as_str()), (Some(2), "boom"));
        let e = check_reply(doc! { "ok": 1, "writeErrors": [{ "code": 11000, "errmsg": "dup" }] }).unwrap_err();
        assert_eq!(e.code, Some(11000));
    }
}
