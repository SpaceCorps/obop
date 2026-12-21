//! What a process does to the database while it starts (`Pg::connect_options`), seen from the
//! wire. Behind a pooler in transaction mode (`OBOP_DB_POOLER=transaction`, PgBouncer) every
//! statement that is prepared has to be prepared and run inside one transaction: outside one, the
//! parse and the bind of a statement can be sent to two different server connections, and the
//! second says that the prepared statement does not exist. The start of a process that tracks
//! nothing must not do that, with any database it could start on before (the history of D75 added
//! a lookup that did). Each test returns early, saying so, when `OBOP_TEST_POSTGRES_URL` is not
//! set.

use obop_storage::{Ddl, OpenOptions, PgPoolConfig, open_options, testing::TestDb};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

/// A proxy in front of a PostgreSQL server that remembers which statements the client prepares
/// or binds, split by whether a transaction was open at that moment (the state the server last
/// reported with ReadyForQuery).
pub(crate) struct Watch {
    /// `host:port` of the proxy.
    pub(crate) addr: String,
    outside: Arc<Mutex<Vec<String>>>,
    inside: Arc<Mutex<Vec<String>>>,
    /// How many times the client waited for the server over statements, counted by one rule
    /// (D108): a message the client cannot go on without the server's answer to is a wait, and
    /// that is a simple Query and a Sync, except a Sync that ends a flight of Close messages
    /// only: the driver sends Close and Sync for a statement it has dropped and does not wait for
    /// the answer. A statement the driver prepares under a name first and runs after (`query`)
    /// costs two waits, one it sends in one go (`query_typed`) one.
    waits: Arc<AtomicUsize>,
    /// The waits of making the connections: the start-up message of each and the password
    /// messages (`p`), which are answered before the client goes on. How many there are depends
    /// on the server's way of logging in (trust, md5, scram), so they are kept apart.
    handshake: Arc<AtomicUsize>,
    /// Every Sync and every simple Query the client sent, waited for or not: the messages of the
    /// rule above, before the Close and Sync of a dropped statement is taken out.
    messages: Arc<AtomicUsize>,
    /// The statements the client prepared under a name (the driver's `query` does), each of which
    /// is a round trip of its own before the statement runs.
    named: Arc<Mutex<Vec<String>>>,
}

impl Watch {
    /// The times the client waited for the server over statements through the proxy so far (see
    /// `waits`).
    pub(crate) fn waits(&self) -> usize {
        self.waits.load(Ordering::SeqCst)
    }

    /// The waits of making the connections so far (see `handshake`).
    pub(crate) fn handshake(&self) -> usize {
        self.handshake.load(Ordering::SeqCst)
    }

    /// The Sync and simple Query messages the client sent through the proxy so far, waited for
    /// or not (see `messages`).
    pub(crate) fn messages(&self) -> usize {
        self.messages.load(Ordering::SeqCst)
    }

    /// The statements prepared under a name so far.
    pub(crate) fn named(&self) -> Vec<String> {
        self.named.lock().unwrap().clone()
    }
}

/// The text of a zero-terminated string at the start of `b`, and the rest.
fn cstr(b: &[u8]) -> (String, &[u8]) {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    (
        String::from_utf8_lossy(&b[..end]).into_owned(),
        b.get(end + 1..).unwrap_or(&[]),
    )
}

pub(crate) fn watch(upstream: String) -> Watch {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let outside = Arc::new(Mutex::new(Vec::<String>::new()));
    let inside = Arc::new(Mutex::new(Vec::<String>::new()));
    let (seen_out, seen_in) = (outside.clone(), inside.clone());
    let waits = Arc::new(AtomicUsize::new(0));
    let handshake = Arc::new(AtomicUsize::new(0));
    let messages = Arc::new(AtomicUsize::new(0));
    let named = Arc::new(Mutex::new(Vec::<String>::new()));
    let (seen_waits, seen_handshake, seen_messages, seen_named) = (
        waits.clone(),
        handshake.clone(),
        messages.clone(),
        named.clone(),
    );
    thread::spawn(move || {
        for client in listener.incoming() {
            let Ok(client) = client else { break };
            let Ok(server) = TcpStream::connect(&upstream) else {
                break;
            };
            let state = Arc::new(AtomicU8::new(b'I'));
            // Server to client: every message is typed and framed; ReadyForQuery carries the
            // state of the transaction.
            {
                let (mut from, mut to) = (server.try_clone().unwrap(), client.try_clone().unwrap());
                let state = state.clone();
                thread::spawn(move || {
                    loop {
                        let mut head = [0u8; 5];
                        if from.read_exact(&mut head).is_err() {
                            break;
                        }
                        let len = u32::from_be_bytes(head[1..5].try_into().unwrap()) as usize - 4;
                        let mut body = vec![0u8; len];
                        if from.read_exact(&mut body).is_err() {
                            break;
                        }
                        if head[0] == b'Z' {
                            state.store(body[0], Ordering::SeqCst);
                        }
                        if to.write_all(&head).is_err() || to.write_all(&body).is_err() {
                            break;
                        }
                    }
                });
            }
            // Client to server: the start-up message has no type byte, everything after it has.
            let (seen_out, seen_in) = (seen_out.clone(), seen_in.clone());
            let (seen_waits, seen_handshake, seen_messages, seen_named) = (
                seen_waits.clone(),
                seen_handshake.clone(),
                seen_messages.clone(),
                seen_named.clone(),
            );
            thread::spawn(move || {
                let (mut from, mut to) = (client, server);
                let mut len = [0u8; 4];
                if from.read_exact(&mut len).is_err() {
                    return;
                }
                let mut startup = vec![0u8; u32::from_be_bytes(len) as usize - 4];
                if from.read_exact(&mut startup).is_err() {
                    return;
                }
                assert_ne!(
                    startup[..4],
                    80_877_103u32.to_be_bytes(),
                    "the test connects without TLS"
                );
                // The start-up message is answered before the client goes on.
                seen_handshake.fetch_add(1, Ordering::SeqCst);
                if to.write_all(&len).is_err() || to.write_all(&startup).is_err() {
                    return;
                }
                // Whether the messages since the last Sync are Close messages only.
                let mut only_close = true;
                loop {
                    let mut head = [0u8; 5];
                    if from.read_exact(&mut head).is_err() {
                        break;
                    }
                    let len = u32::from_be_bytes(head[1..5].try_into().unwrap()) as usize - 4;
                    let mut body = vec![0u8; len];
                    if from.read_exact(&mut body).is_err() {
                        break;
                    }
                    // What the client waits for: a simple Query, and a Sync unless it ends a flight
                    // of Close messages only (a dropped statement); a password message is a wait
                    // of the connection.
                    match head[0] {
                        b'p' => {
                            seen_handshake.fetch_add(1, Ordering::SeqCst);
                        }
                        b'Q' => {
                            seen_messages.fetch_add(1, Ordering::SeqCst);
                            seen_waits.fetch_add(1, Ordering::SeqCst);
                            only_close = true;
                        }
                        b'S' => {
                            seen_messages.fetch_add(1, Ordering::SeqCst);
                            if !only_close {
                                seen_waits.fetch_add(1, Ordering::SeqCst);
                            }
                            only_close = true;
                        }
                        b'C' | b'X' => {}
                        _ => only_close = false,
                    }
                    // Parse (a statement is prepared) and Bind (a prepared one is run).
                    let what = match head[0] {
                        b'P' => {
                            let (name, rest) = cstr(&body);
                            if !name.is_empty() {
                                seen_named.lock().unwrap().push(cstr(rest).0);
                            }
                            Some(format!("parse {name:?}: {}", cstr(rest).0))
                        }
                        b'B' => {
                            let (_portal, rest) = cstr(&body);
                            Some(format!("bind {:?}", cstr(rest).0))
                        }
                        _ => None,
                    };
                    if let Some(what) = what {
                        let open = state.load(Ordering::SeqCst) != b'I';
                        let list = if open { &seen_in } else { &seen_out };
                        list.lock().unwrap().push(what);
                    }
                    if to.write_all(&head).is_err() || to.write_all(&body).is_err() {
                        break;
                    }
                }
            });
        }
    });
    Watch {
        addr,
        outside,
        inside,
        waits,
        handshake,
        messages,
        named,
    }
}

/// `url` with its host and port replaced by `hostport`, and the `host:port` it had.
pub(crate) fn through(url: &str, hostport: &str) -> (String, String) {
    let at = url
        .find('@')
        .map_or(url.find("://").unwrap() + 3, |i| i + 1);
    let end = at + url[at..].find('/').unwrap();
    (
        format!("{}{hostport}{}", &url[..at], &url[end..]),
        url[at..end].to_string(),
    )
}

#[test]
fn a_start_prepares_and_binds_only_inside_a_transaction() {
    let Some(db) = TestDb::new() else {
        return;
    };
    let (_, upstream) = through(db.url(), "x");
    let w = watch(upstream);
    let (url, _) = through(db.url(), &w.addr);
    let start = |what: &str, ddl: Ddl| {
        let pg = open_options(
            &url,
            &OpenOptions {
                pool: Some(PgPoolConfig::one_shot()),
                ddl,
            },
        )
        .unwrap_or_else(|e| panic!("{what}: {e}"));
        drop(pg);
        let outside = w.outside.lock().unwrap().clone();
        assert!(
            outside.is_empty(),
            "{what}: the start prepared or bound outside a transaction, which a pooler in \
             transaction mode may route to another server connection: {outside:#?}"
        );
    };
    // A new database (the record store is made), the same one again (the record store is there:
    // an older database), and one that also has the history.
    start("a new database", Ddl::IfMissing);
    let looked_inside = w.inside.lock().unwrap().len();
    assert!(
        looked_inside > 0,
        "the proxy sees the statements of the start"
    );
    start("an older database, IfMissing", Ddl::IfMissing);
    start("an older database, Never", Ddl::Never);
    obop_storage::schema::owner_install(db.url()).unwrap();
    start("a database with the history, IfMissing", Ddl::IfMissing);
    start("a database with the history, Never", Ddl::Never);
}
