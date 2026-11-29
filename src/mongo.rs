//! Minimal MongoDB client speaking the legacy `OP_QUERY`/`OP_REPLY` wire protocol.
//!
//! The stack runs `mongo:3.4`, which predates `OP_MSG` (3.6+) and is therefore not supported
//! by the official Rust driver. Database commands (`insert`, `find`, `getMore`, `count`,
//! `delete`, `buildInfo`) sent as `OP_QUERY` against `<db>.$cmd` work on every server from 3.2
//! through 5.0, which covers the image used here.

use bson::{doc, Bson, Document};
use std::fmt;
use std::io::Cursor;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Mutex;

const OP_REPLY: i32 = 1;
const OP_QUERY: i32 = 2004;
const QUERY_FAILURE: i32 = 1 << 1;
const MAX_IDLE_CONNECTIONS: usize = 64;
const MAX_MESSAGE_SIZE: usize = 48 * 1024 * 1024;

#[derive(Debug)]
pub enum MongoError {
    Io(std::io::Error),
    Timeout,
    Protocol(String),
    Command { code: i32, message: String },
}

impl fmt::Display for MongoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MongoError::Io(e) => write!(f, "I/O error talking to MongoDB: {e}"),
            MongoError::Timeout => write!(f, "timed out talking to MongoDB"),
            MongoError::Protocol(m) => write!(f, "MongoDB protocol error: {m}"),
            MongoError::Command { code, message } => {
                write!(f, "MongoDB command failed ({code}): {message}")
            }
        }
    }
}

impl std::error::Error for MongoError {}

impl From<std::io::Error> for MongoError {
    fn from(e: std::io::Error) -> Self {
        MongoError::Io(e)
    }
}

impl MongoError {
    fn is_retryable(&self) -> bool {
        matches!(self, MongoError::Io(_) | MongoError::Protocol(_))
    }
}

/// Connection settings parsed from a `mongodb://host[:port][/database]` URI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MongoUri {
    pub address: String,
    pub database: String,
}

impl MongoUri {
    pub fn parse(uri: &str) -> Result<Self, String> {
        let rest = uri
            .strip_prefix("mongodb://")
            .ok_or_else(|| format!("unsupported MongoDB URI (expected mongodb://): {uri}"))?;
        let (hosts, path) = match rest.split_once('/') {
            Some((h, p)) => (h, p),
            None => (rest, ""),
        };
        let hosts = hosts.rsplit('@').next().unwrap_or(hosts);
        let host = hosts.split(',').next().unwrap_or_default();
        if host.is_empty() {
            return Err(format!("MongoDB URI has no host: {uri}"));
        }
        let address = if host.starts_with('[') || host.contains(':') {
            host.to_string()
        } else {
            format!("{host}:27017")
        };
        let database = path.split('?').next().unwrap_or_default();
        let database = if database.is_empty() {
            "test"
        } else {
            database
        };
        Ok(MongoUri {
            address,
            database: database.to_string(),
        })
    }
}

pub struct MongoClient {
    uri: MongoUri,
    idle: Mutex<Vec<TcpStream>>,
    request_id: AtomicI32,
    connect_timeout: Duration,
    op_timeout: Duration,
}

impl MongoClient {
    pub fn new(uri: MongoUri) -> Self {
        MongoClient {
            uri,
            idle: Mutex::new(Vec::new()),
            request_id: AtomicI32::new(1),
            connect_timeout: Duration::from_secs(10),
            op_timeout: Duration::from_secs(30),
        }
    }

    pub fn database(&self) -> &str {
        &self.uri.database
    }

    async fn checkout(&self) -> Result<(TcpStream, bool), MongoError> {
        if let Some(stream) = self.idle.lock().await.pop() {
            return Ok((stream, true));
        }
        let stream =
            tokio::time::timeout(self.connect_timeout, TcpStream::connect(&self.uri.address))
                .await
                .map_err(|_| MongoError::Timeout)??;
        stream.set_nodelay(true)?;
        Ok((stream, false))
    }

    async fn checkin(&self, stream: TcpStream) {
        let mut idle = self.idle.lock().await;
        if idle.len() < MAX_IDLE_CONNECTIONS {
            idle.push(stream);
        }
    }

    /// Runs a database command and returns its reply, failing if `ok` is not 1.
    pub async fn command(&self, command: Document) -> Result<Document, MongoError> {
        let message = self.encode_query(&command)?;
        let (mut stream, pooled) = self.checkout().await?;
        let result = self.round_trip(&mut stream, &message).await;
        let reply = match result {
            Ok(reply) => {
                self.checkin(stream).await;
                reply
            }
            // A pooled connection may have been closed by the server (e.g. a restart);
            // retry exactly once on a fresh connection.
            Err(e) if pooled && e.is_retryable() => {
                drop(stream);
                self.idle.lock().await.clear();
                let (mut fresh, _) = self.checkout().await?;
                let reply = self.round_trip(&mut fresh, &message).await?;
                self.checkin(fresh).await;
                reply
            }
            Err(e) => return Err(e),
        };
        check_ok(reply)
    }

    fn encode_query(&self, command: &Document) -> Result<Vec<u8>, MongoError> {
        let mut body = Vec::with_capacity(256);
        body.extend_from_slice(&0i32.to_le_bytes()); // flags
        body.extend_from_slice(self.uri.database.as_bytes());
        body.extend_from_slice(b".$cmd\0");
        body.extend_from_slice(&0i32.to_le_bytes()); // numberToSkip
        body.extend_from_slice(&(-1i32).to_le_bytes()); // numberToReturn
        command
            .to_writer(&mut body)
            .map_err(|e| MongoError::Protocol(e.to_string()))?;
        let request_id = self.request_id.fetch_add(1, Ordering::Relaxed);
        let mut message = Vec::with_capacity(body.len() + 16);
        message.extend_from_slice(&((body.len() + 16) as i32).to_le_bytes());
        message.extend_from_slice(&request_id.to_le_bytes());
        message.extend_from_slice(&0i32.to_le_bytes());
        message.extend_from_slice(&OP_QUERY.to_le_bytes());
        message.extend_from_slice(&body);
        Ok(message)
    }

    async fn round_trip(
        &self,
        stream: &mut TcpStream,
        message: &[u8],
    ) -> Result<Document, MongoError> {
        tokio::time::timeout(self.op_timeout, async {
            stream.write_all(message).await?;
            let mut len_buf = [0u8; 4];
            stream.read_exact(&mut len_buf).await?;
            let len = i32::from_le_bytes(len_buf);
            if len < 36 || len as usize > MAX_MESSAGE_SIZE {
                return Err(MongoError::Protocol(format!("invalid reply length {len}")));
            }
            let mut buf = vec![0u8; len as usize - 4];
            stream.read_exact(&mut buf).await?;
            decode_reply(&buf)
        })
        .await
        .map_err(|_| MongoError::Timeout)?
    }

    pub async fn insert_one(&self, collection: &str, document: Document) -> Result<(), MongoError> {
        let reply = self
            .command(doc! { "insert": collection, "documents": [document], "ordered": true })
            .await?;
        if let Ok(errors) = reply.get_array("writeErrors") {
            if let Some(Bson::Document(err)) = errors.first() {
                return Err(MongoError::Command {
                    code: number(err.get("code")).unwrap_or(0.0) as i32,
                    message: err.get_str("errmsg").unwrap_or("write error").to_string(),
                });
            }
        }
        Ok(())
    }

    pub async fn find(
        &self,
        collection: &str,
        filter: Document,
        sort: Option<Document>,
        skip: u64,
        limit: Option<u64>,
    ) -> Result<Vec<Document>, MongoError> {
        let mut command = doc! { "find": collection, "filter": filter };
        if let Some(sort) = sort.filter(|s| !s.is_empty()) {
            command.insert("sort", sort);
        }
        if skip > 0 {
            command.insert("skip", skip as i64);
        }
        if let Some(limit) = limit {
            command.insert("limit", limit as i64);
            command.insert("batchSize", limit.max(1) as i64);
        }
        let reply = self.command(command).await?;
        let (mut docs, mut cursor_id) = read_cursor(&reply, "firstBatch")?;
        while cursor_id != 0 {
            let reply = self
                .command(doc! { "getMore": cursor_id, "collection": collection })
                .await?;
            let (more, next) = read_cursor(&reply, "nextBatch")?;
            docs.extend(more);
            cursor_id = next;
        }
        Ok(docs)
    }

    pub async fn count(&self, collection: &str, filter: Document) -> Result<u64, MongoError> {
        let reply = self
            .command(doc! { "count": collection, "query": filter })
            .await?;
        Ok(number(reply.get("n")).unwrap_or(0.0) as u64)
    }

    pub async fn delete_one(&self, collection: &str, filter: Document) -> Result<u64, MongoError> {
        let reply = self
            .command(doc! { "delete": collection, "deletes": [{ "q": filter, "limit": 1 }] })
            .await?;
        Ok(number(reply.get("n")).unwrap_or(0.0) as u64)
    }

    pub async fn build_info(&self) -> Result<Document, MongoError> {
        self.command(doc! { "buildInfo": 1 }).await
    }
}

fn decode_reply(buf: &[u8]) -> Result<Document, MongoError> {
    let int = |at: usize| i32::from_le_bytes(buf[at..at + 4].try_into().expect("4 bytes"));
    // buf starts after messageLength: requestID(0) responseTo(4) opCode(8) flags(12)
    // cursorID(16..24) startingFrom(24) numberReturned(28) documents(32..)
    let op_code = int(8);
    if op_code != OP_REPLY {
        return Err(MongoError::Protocol(format!("unexpected opCode {op_code}")));
    }
    let flags = int(12);
    let returned = int(28);
    if returned < 1 {
        return Err(MongoError::Protocol("reply contained no documents".into()));
    }
    let document = Document::from_reader(&mut Cursor::new(&buf[32..]))
        .map_err(|e| MongoError::Protocol(e.to_string()))?;
    if flags & QUERY_FAILURE != 0 {
        return Err(MongoError::Command {
            code: number(document.get("code")).unwrap_or(0.0) as i32,
            message: document
                .get_str("$err")
                .unwrap_or("query failure")
                .to_string(),
        });
    }
    Ok(document)
}

fn check_ok(reply: Document) -> Result<Document, MongoError> {
    if number(reply.get("ok")) == Some(1.0) {
        Ok(reply)
    } else {
        Err(MongoError::Command {
            code: number(reply.get("code")).unwrap_or(0.0) as i32,
            message: reply
                .get_str("errmsg")
                .unwrap_or("command failed")
                .to_string(),
        })
    }
}

fn read_cursor(reply: &Document, batch: &str) -> Result<(Vec<Document>, i64), MongoError> {
    let cursor = reply
        .get_document("cursor")
        .map_err(|_| MongoError::Protocol("reply has no cursor".into()))?;
    let id = match cursor.get("id") {
        Some(Bson::Int64(v)) => *v,
        Some(Bson::Int32(v)) => *v as i64,
        _ => 0,
    };
    let docs = cursor
        .get_array(batch)
        .map_err(|_| MongoError::Protocol(format!("cursor has no {batch}")))?
        .iter()
        .filter_map(|b| b.as_document().cloned())
        .collect();
    Ok((docs, id))
}

/// Reads any BSON numeric value as `f64`.
pub fn number(value: Option<&Bson>) -> Option<f64> {
    match value? {
        Bson::Double(v) => Some(*v),
        Bson::Int32(v) => Some(*v as f64),
        Bson::Int64(v) => Some(*v as f64),
        Bson::Decimal128(v) => v.to_string().parse().ok(),
        Bson::Boolean(v) => Some(if *v { 1.0 } else { 0.0 }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_uris() {
        assert_eq!(
            MongoUri::parse("mongodb://orders-db:27017/data").unwrap(),
            MongoUri {
                address: "orders-db:27017".into(),
                database: "data".into()
            }
        );
        assert_eq!(
            MongoUri::parse("mongodb://user:pw@db/orders?w=1").unwrap(),
            MongoUri {
                address: "db:27017".into(),
                database: "orders".into()
            }
        );
        assert_eq!(MongoUri::parse("mongodb://db").unwrap().database, "test");
        assert!(MongoUri::parse("postgres://db").is_err());
    }

    #[test]
    fn encodes_op_query_header() {
        let client = MongoClient::new(MongoUri::parse("mongodb://db/data").unwrap());
        let msg = client.encode_query(&doc! { "ping": 1 }).unwrap();
        assert_eq!(
            i32::from_le_bytes(msg[0..4].try_into().unwrap()) as usize,
            msg.len()
        );
        assert_eq!(
            i32::from_le_bytes(msg[12..16].try_into().unwrap()),
            OP_QUERY
        );
        assert_eq!(&msg[20..30], b"data.$cmd\0");
    }

    #[test]
    fn decodes_reply_and_failures() {
        let mut reply = Vec::new();
        let body = doc! { "ok": 1.0, "n": 3 };
        let mut doc_bytes = Vec::new();
        body.to_writer(&mut doc_bytes).unwrap();
        reply.extend_from_slice(&7i32.to_le_bytes());
        reply.extend_from_slice(&1i32.to_le_bytes());
        reply.extend_from_slice(&OP_REPLY.to_le_bytes());
        reply.extend_from_slice(&0i32.to_le_bytes());
        reply.extend_from_slice(&0i64.to_le_bytes());
        reply.extend_from_slice(&0i32.to_le_bytes());
        reply.extend_from_slice(&1i32.to_le_bytes());
        reply.extend_from_slice(&doc_bytes);
        let decoded = check_ok(decode_reply(&reply).unwrap()).unwrap();
        assert_eq!(number(decoded.get("n")), Some(3.0));
        assert!(check_ok(doc! { "ok": 0.0, "errmsg": "boom", "code": 2 }).is_err());
    }
}
