//! Live speech is a transport for ai.status / ai.configure. Authenticate in the first
//! frame (never a URL), and keep provider credentials and session control server-side.
use super::{HeaderMap, HttpState, J, Shared, State, Surface, Value, json};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use obop_connectors::assistant::{self, Sent, Service};
use std::sync::Arc;
use tokio::time::{Duration, Instant, timeout};
use tokio_tungstenite::{
    client_async_tls,
    tungstenite::{Message as Up, client::IntoClientRequest},
};

const WAIT: Duration = Duration::from_secs(12);
static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(32);

pub(super) async fn open(State(state): Shared, ws: WebSocketUpgrade) -> Response {
    ws.max_message_size(24000)
        .max_frame_size(24000)
        .on_upgrade(move |mut socket| async move {
            // Fail closed on broken streams, including a stalled upstream write.
            if !matches!(
                timeout(Duration::from_secs(3550), run(state, &mut socket)).await,
                Ok(Ok(()))
            ) {
                let _ = timeout(
                    WAIT,
                    socket.send(Message::Text(r#"{"type":"error"}"#.into())),
                )
                .await;
            }
        })
}

struct Access {
    token: String,
    usage: String,
    requested: String,
}
#[derive(PartialEq)]
struct Destination {
    base: String,
    key: String,
    model: String,
    in_eu: bool,
}
impl Access {
    fn check(&self, s: &HttpState, start: bool) -> Option<Destination> {
        let mut h = HeaderMap::new();
        h.insert(
            "authorization",
            format!("Bearer {}", self.token).parse().ok()?,
        );
        let (p, vault) = s.auth(&h).ok()?;
        if !p.is_person() {
            return None;
        }
        let b = &*s.shared.backend;
        if start {
            obop_storage::limit::hit(b, &format!("rl:transcribe:{}", p.id), 12, 60_000).ok()?;
        }
        let status = vault
            .with(|v| {
                s.dispatcher.call(
                    Surface::Rest,
                    &p,
                    v,
                    "ai.status",
                    &Value::from_json(&json!({})),
                )
            })
            .ok()?
            .ok()?
            .value
            .to_json();
        if status["enabled"] != true
            || status["configured"] != true
            || !status["settings_error"].is_null()
        {
            return None;
        }
        let model = status["transcription"][&self.usage].as_str()?;
        if !status["transcription_models"]
            .as_array()?
            .iter()
            .any(|m| m == model)
        {
            return None;
        }
        if model != self.requested {
            return None;
        }
        let (name, id) = assistant::proxy::route(model);
        let target = if name.is_empty() {
            Destination {
                base: std::env::var("OBOP_TRANSCRIPTION_BASE_URL")
                    .unwrap_or_else(|_| "https://api.openai.com".into()),
                key: std::env::var("OBOP_TRANSCRIPTION_KEY").ok()?,
                model: id.into(),
                in_eu: std::env::var("OBOP_TRANSCRIPTION_EU").as_deref() == Ok("1"),
            }
        } else {
            let proxy = assistant::proxy::get(b, if name == "primary" { "" } else { name }).ok()?;
            if !proxy.available.iter().any(|m| m == id) {
                return None;
            }
            let c = proxy.connected?;
            let (_, ring) = s.dispatcher.shared_parts()?;
            let opened = obop_keys::legacy::open_any(
                &ring,
                assistant::proxy::KEY_PURPOSE,
                None,
                &c.sealed_key,
            )
            .ok()?;
            Destination {
                base: c.base_url,
                key: String::from_utf8(opened).ok()?,
                model: id.into(),
                in_eu: c.in_eu,
            }
        };
        let url = url::Url::parse(&target.base).ok()?;
        if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
            return None;
        }
        let service = Service {
            host: Some(url.host_str()?.into()),
            in_eu: target.in_eu,
            on: true,
        };
        if let Err(why) = assistant::authorise(b, &service) {
            let _ = assistant::refused(b, &p.id, &why);
            return None;
        }
        if start {
            assistant::leaves(
                b,
                &p.id,
                None,
                &Sent {
                    what: vec![format!("audio.{}", self.usage)],
                    ..Sent::default()
                },
            )
            .ok()?;
        }
        Some(target)
    }
    async fn allowed(self: &Arc<Self>, s: &Arc<HttpState>, start: bool) -> Result<Destination, ()> {
        let (access, state) = (self.clone(), s.clone());
        tokio::task::spawn_blocking(move || access.check(&state, start))
            .await
            .map_err(|_| ())?
            .ok_or(())
    }
}

fn update(model: &str) -> J {
    json!({"type":"session.update","session":{"type":"transcription","audio":{"input":{
        "format":{"type":"audio/pcm","rate":24000},"transcription":{"model":model},"turn_detection":null
    }}}})
}

// Only speech events cross the boundary. Drop upstream diagnostics, identifiers other than
// turn IDs, credentials and session metadata.
fn speech(event: &J) -> Option<J> {
    let id = event["item_id"].as_str()?;
    match event["type"].as_str()? {
        "input_audio_buffer.committed" => Some(json!({"type":"turn","id":id})),
        "conversation.item.input_audio_transcription.delta" => {
            Some(json!({"type":"delta","id":id,"text":event["delta"].as_str()?}))
        }
        "conversation.item.input_audio_transcription.completed" => {
            Some(json!({"type":"final","id":id,"text":event["transcript"].as_str()?}))
        }
        _ => None,
    }
}

async fn run(s: Arc<HttpState>, client: &mut WebSocket) -> Result<(), ()> {
    let Some(Ok(Message::Text(first))) = timeout(WAIT, client.recv()).await.map_err(|_| ())? else {
        return Err(());
    };
    let auth: J = serde_json::from_str(&first).map_err(|_| ())?;
    let access = Arc::new(Access {
        token: auth["token"].as_str().ok_or(())?.to_owned(),
        usage: auth["usage"].as_str().ok_or(())?.to_owned(),
        requested: auth["model"].as_str().ok_or(())?.to_owned(),
    });
    let _slot = SLOTS.try_acquire().map_err(|_| ())?;
    let target = access.allowed(&s, true).await?;
    let model = target.model.clone();
    let base = target.base.clone();
    // Pin the outbound connection to vetted addresses. Keep the original host for TLS.
    let vetted = tokio::task::spawn_blocking(move || {
        let url = url::Url::parse(&base).ok()?;
        let host = url.host_str()?.to_owned();
        obop_connectors::net::Client::new(Default::default())
            .vet(&base, &[host])
            .ok()
    })
    .await
    .map_err(|_| ())?
    .ok_or(())?;
    let mut url = vetted.url;
    let path = format!(
        "{}/v1/realtime",
        url.path().trim_end_matches('/').trim_end_matches("/v1")
    );
    url.set_scheme("wss")?;
    url.set_path(&path);
    url.set_query(None);
    url.query_pairs_mut()
        .append_pair("intent", "transcription")
        .append_pair("model", &model);
    let mut req = url.as_str().into_client_request().map_err(|_| ())?;
    req.headers_mut().insert(
        "authorization",
        format!("Bearer {}", target.key.trim())
            .parse()
            .map_err(|_| ())?,
    );
    let stream = timeout(WAIT, tokio::net::TcpStream::connect(&vetted.addrs[..]))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
    let (mut upstream, _) = timeout(WAIT, client_async_tls(req, stream))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
    upstream
        .send(Up::Text(update(&model).to_string().into()))
        .await
        .map_err(|_| ())?;
    let start = Instant::now();
    let mut ready = false;
    let mut bytes = 0u64;
    let mut turn = 0;
    let mut check = start + Duration::from_secs(60);
    let mut deadline = start + WAIT;
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => return Err(()),
            _ = tokio::time::sleep_until(check) => {
                if access.allowed(&s, false).await? != target {
                    return Err(());
                }
                check = Instant::now() + Duration::from_secs(60);
            }
            msg = client.recv() => {
                let Some(Ok(msg)) = msg else { break };
                let event = match msg {
                    Message::Close(_) => break,
                    Message::Ping(_) | Message::Pong(_) => continue,
                    Message::Binary(data) if ready && !data.is_empty() && data.len().is_multiple_of(2) => {
                        bytes += data.len() as u64;
                        turn += data.len();
                        // Limit the stream to real time plus a small network jitter buffer.
                        if bytes > (start.elapsed().as_secs() + 5) * 48000 || turn > 48000 * 35 {
                            return Err(());
                        }
                        json!({"type":"input_audio_buffer.append","audio":STANDARD.encode(data)})
                    }
                    Message::Text(t) if ready && t == "commit" && turn >= 4800 => {
                        turn = 0;
                        json!({"type":"input_audio_buffer.commit"})
                    }
                    Message::Text(t) if ready && t == "idle" => {
                        deadline = Instant::now() + Duration::from_secs(45);
                        continue;
                    }
                    _ => return Err(()),
                };
                deadline = Instant::now() + Duration::from_secs(45);
                timeout(WAIT, upstream.send(Up::Text(event.to_string().into())))
                    .await.map_err(|_| ())?.map_err(|_| ())?;
            }
            msg = upstream.next() => {
                let msg = msg.ok_or(())?.map_err(|_| ())?;
                let Up::Text(t) = msg else {
                    if msg.is_close() { return Err(()); }
                    continue;
                };
                let event: J = serde_json::from_str(&t).map_err(|_| ())?;
                let out = match event["type"].as_str() {
                    Some("session.updated") if !ready => {
                        let session = &event["session"];
                        if session["type"] != "transcription"
                            || session["audio"]["input"]["transcription"]["model"] != model {
                            return Err(());
                        }
                        ready = true;
                        deadline = Instant::now() + Duration::from_secs(45);
                        json!({"type":"ready"})
                    }
                    Some("error" | "conversation.item.input_audio_transcription.failed") => return Err(()),
                    _ => {
                        let Some(out) = speech(&event) else { continue };
                        out
                    }
                };
                timeout(WAIT, client.send(Message::Text(out.to_string().into())))
                    .await.map_err(|_| ())?.map_err(|_| ())?;
            }
        }
    }
    let _ = upstream.close(None).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_transcript_text_and_turn_ids_leave() {
        assert_eq!(
            speech(&json!({"type":"error","item_id":"i","message":"secret"})),
            None
        );
        assert_eq!(
            speech(
                &json!({"type":"conversation.item.input_audio_transcription.delta","item_id":"i","delta":"hej","secret":"no"})
            ),
            Some(json!({"type":"delta","id":"i","text":"hej"}))
        );
        assert_eq!(
            update("gpt-live-transcribe")["session"]["audio"]["input"]["format"]["rate"],
            24000
        );
    }
}
