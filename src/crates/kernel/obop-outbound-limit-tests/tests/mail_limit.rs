//! Only `send_mail` takes a request over the client's own size, up to 20 MiB, with a minute.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpListener;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use obop_outbound::net::{
    CALL_TIMEOUT_CEILING, CallLimits, Client, ClientConfig, MAIL_REQUEST_CEILING, NetError, Request,
};

/// A provider on loopback: it reads each request with its body, tells how many bytes the body
/// had, and answers after `delay`.
fn provider(delay: Duration) -> (String, Receiver<usize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "http://127.0.0.1:{}/send",
        listener.local_addr().unwrap().port()
    );
    let (seen, received) = channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { break };
            let seen = seen.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream);
                let mut length = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let lower = line.to_ascii_lowercase();
                    if let Some(v) = lower.strip_prefix("content-length:") {
                        length = v.trim().parse().unwrap_or(0);
                    }
                    if line == "\r\n" {
                        break;
                    }
                }
                let mut body = vec![0u8; length];
                if reader.read_exact(&mut body).is_err() {
                    return;
                }
                let _ = seen.send(body.len());
                std::thread::sleep(delay);
                let _ = reader.get_mut().write_all(
                    b"HTTP/1.1 202 Accepted\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                );
            });
        }
    });
    (url, received)
}

fn client() -> Client {
    Client::new(ClientConfig {
        allow_loopback: true,
        ..ClientConfig::default()
    })
}

fn request<'a>(url: &'a str, hosts: &'a [String], len: usize) -> Request<'a> {
    Request {
        method: "POST",
        url,
        headers: vec![("Content-Type".into(), "text/plain".into())],
        body: Some(vec![b'a'; len]),
        allowed_hosts: hosts,
    }
}

fn loopback() -> Vec<String> {
    vec!["127.0.0.1".into()]
}

#[test]
fn every_other_call_is_still_refused_over_one_mebibyte() {
    let (url, received) = provider(Duration::ZERO);
    let hosts = loopback();
    let c = client();
    assert_eq!(c.config().max_request, 1024 * 1024);
    let over = 1024 * 1024 + 1;
    let refused = NetError::TooLarge("the request body");
    assert_eq!(c.send(request(&url, &hosts, over)).unwrap_err(), refused);
    assert_eq!(
        c.send_within(request(&url, &hosts, over), Duration::from_secs(5))
            .unwrap_err(),
        refused
    );
    let asked = CallLimits {
        timeout: Some(CALL_TIMEOUT_CEILING),
        max_response: Some(usize::MAX),
    };
    assert_eq!(
        c.send_with(request(&url, &hosts, over), asked).unwrap_err(),
        refused
    );
    let streamed = c.send_stream(
        request(&url, &hosts, over),
        asked,
        &mut |_, _| obop_outbound::net::BodyUse::Ignore,
        &mut |_| true,
    );
    assert_eq!(streamed.unwrap_err(), refused);
    // Nothing left the client, and exactly the limit still goes.
    assert!(received.try_recv().is_err());
    assert_eq!(c.send(request(&url, &hosts, over - 1)).unwrap().status, 202);
    assert_eq!(received.recv().unwrap(), over - 1);
}

#[test]
fn the_mail_call_takes_twenty_mebibytes_and_not_one_byte_more() {
    let (url, received) = provider(Duration::ZERO);
    let hosts = loopback();
    let c = client();
    assert_eq!(MAIL_REQUEST_CEILING, 20 * 1024 * 1024);
    let full = request(&url, &hosts, MAIL_REQUEST_CEILING);
    assert_eq!(c.send_mail(full).unwrap().status, 202);
    assert_eq!(received.recv().unwrap(), MAIL_REQUEST_CEILING);
    let over = request(&url, &hosts, MAIL_REQUEST_CEILING + 1);
    assert_eq!(
        c.send_mail(over).unwrap_err(),
        NetError::TooLarge("the request body")
    );
    assert!(received.try_recv().is_err());
}

#[test]
fn the_mail_call_keeps_the_rules_about_the_address() {
    let (url, received) = provider(Duration::ZERO);
    let c = client();
    let elsewhere = vec!["mail.example.com".to_string()];
    assert_eq!(
        c.send_mail(request(&url, &elsewhere, 10)).unwrap_err(),
        NetError::HostNotAllowed("127.0.0.1".into())
    );
    let hosts = loopback();
    let closed = Client::new(ClientConfig::default());
    assert!(matches!(
        closed.send_mail(request(&url, &hosts, 10)),
        Err(NetError::BadUrl(_))
    ));
    assert!(received.try_recv().is_err());
}

#[test]
fn the_mail_call_is_not_cut_at_the_client_s_own_time() {
    let (url, _received) = provider(Duration::from_millis(1500));
    let hosts = loopback();
    let c = Client::new(ClientConfig {
        allow_loopback: true,
        timeout: Duration::from_millis(300),
        ..ClientConfig::default()
    });
    assert_eq!(
        c.send(request(&url, &hosts, 10)).unwrap_err(),
        NetError::Timeout
    );
    assert_eq!(c.send_mail(request(&url, &hosts, 10)).unwrap().status, 202);
}

/// Takes a minute, so it is run by hand: `cargo test -p obop-outbound-limit-tests -- --ignored`.
#[test]
#[ignore = "takes a minute"]
fn the_mail_call_gives_up_after_a_minute() {
    let (url, _received) = provider(Duration::from_secs(90));
    let hosts = loopback();
    let started = std::time::Instant::now();
    assert_eq!(
        client().send_mail(request(&url, &hosts, 10)).unwrap_err(),
        NetError::Timeout
    );
    let took = started.elapsed();
    assert!(
        took >= Duration::from_secs(59) && took < Duration::from_secs(75),
        "{took:?}"
    );
}
