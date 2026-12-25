//! A shop over the bundled packages, the public site and a local stand-in for Stripe.

use obop_commands::{
    CallError, Dispatcher, HookReply, PaymentPort, Principal, PublicApi, Store, Surface, Value,
    Vault,
};
use obop_connectors::net::{Client, ClientConfig};
use obop_connectors::webhook::stripe_signature;
use obop_payments::{Config, Payments, StaticKeys, StripeKeys};
use obop_pkg::{Bundled, Installer, Marketplace};
use obop_site::http::{Req, Resp};
use obop_site::{Config as SiteConfig, Site};
use obop_storage::Fields;
use serde_json::{Value as J, json};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

pub const KEY: &str = "sk_test_local_stand_in_not_a_real_key";
pub const SECRET: &str = "whsec_local_stand_in_not_a_real_secret";
const CSRF: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

pub const ORDER: &str = "ecommerce_order";
pub const PAYMENT: &str = "ecommerce_payment";
pub const LISTING: &str = "ecommerce_listing";
pub const SHIPPING: &str = "ecommerce_shipping_method";

// ---- the stand-in for Stripe ------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Sess {
    pub amount: i64,
    pub currency: String,
    pub status: &'static str,
    pub payment_status: &'static str,
    pub pi: Option<String>,
}

#[derive(Default)]
pub struct StandState {
    pub sessions: HashMap<String, Sess>,
    /// `method path` of every request, in order.
    pub log: Vec<String>,
    /// The amounts of the refunds made, by the idempotency key they were asked with.
    pub refunds: HashMap<String, (String, i64)>,
    n: u32,
}

pub struct Stand {
    port: u16,
    pub st: Arc<Mutex<StandState>>,
}

impl Stand {
    fn start() -> Stand {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let st: Arc<Mutex<StandState>> = Arc::default();
        let shared = st.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { break };
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let n = s.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).to_string();
                    if let Some(h) = text.find("\r\n\r\n") {
                        let len = text[..h]
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                            })
                            .unwrap_or(0);
                        if buf.len() >= h + 4 + len {
                            break;
                        }
                    }
                }
                let text = String::from_utf8_lossy(&buf).to_string();
                let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
                let mut parts = head.lines().next().unwrap_or("").split(' ');
                let method = parts.next().unwrap_or("").to_string();
                let path = parts.next().unwrap_or("").to_string();
                let header = |name: &str| {
                    head.lines()
                        .filter_map(|l| l.split_once(':'))
                        .find(|(k, _)| k.trim().eq_ignore_ascii_case(name))
                        .map(|(_, v)| v.trim().to_string())
                };
                let form: HashMap<String, String> = url::form_urlencoded::parse(body.as_bytes())
                    .map(|(k, v)| (k.into_owned(), v.into_owned()))
                    .collect();
                let (status, out) = if header("authorization").as_deref()
                    == Some(format!("Bearer {KEY}").as_str())
                {
                    let mut g = shared.lock().unwrap();
                    g.log.push(format!("{method} {path}"));
                    respond(&mut g, &method, &path, &form, header("idempotency-key"))
                } else {
                    (
                        401,
                        json!({"error": {"message": "Invalid API Key"}}).to_string(),
                    )
                };
                let reply = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{out}",
                    out.len()
                );
                let _ = s.write_all(reply.as_bytes());
            }
        });
        Stand { port, st }
    }

    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// The sessions, oldest first.
    pub fn sessions(&self) -> Vec<(String, Sess)> {
        let g = self.st.lock().unwrap();
        let mut v: Vec<_> = g.sessions.clone().into_iter().collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }

    pub fn session(&self, id: &str) -> Sess {
        self.st.lock().unwrap().sessions[id].clone()
    }

    pub fn set(&self, id: &str, f: impl FnOnce(&mut Sess)) {
        f(self.st.lock().unwrap().sessions.get_mut(id).unwrap());
    }

    /// The buyer paid on Stripe's page.
    pub fn pay(&self, id: &str) {
        self.set(id, |s| {
            s.status = "complete";
            s.payment_status = "paid";
            s.pi = Some("pi_test_1".into());
        });
    }

    /// The sum of the amounts Stripe gave back.
    pub fn refunded(&self) -> i64 {
        self.st.lock().unwrap().refunds.values().map(|r| r.1).sum()
    }
}

fn respond(
    g: &mut StandState,
    method: &str,
    path: &str,
    form: &HashMap<String, String>,
    idempotency_key: Option<String>,
) -> (u16, String) {
    let err = |status: u16, msg: &str| (status, json!({"error": {"message": msg}}).to_string());
    let value = |k: &str| form.get(k).cloned().unwrap_or_default();
    let session = |p: &str| p.trim_start_matches("/v1/checkout/sessions/").to_string();
    match (method, path) {
        ("POST", "/v1/checkout/sessions") => {
            g.n += 1;
            let id = format!("cs_test_{:08}", g.n);
            let amount = value("line_items[0][price_data][unit_amount]")
                .parse()
                .unwrap_or(-1);
            let currency = value("line_items[0][price_data][currency]").to_uppercase();
            g.sessions.insert(
                id.clone(),
                Sess {
                    amount,
                    currency: currency.clone(),
                    status: "open",
                    payment_status: "unpaid",
                    pi: None,
                },
            );
            (
                200,
                json!({"id": id, "url": format!("https://checkout.stripe.test/c/pay/{id}"),
                       "status": "open", "payment_status": "unpaid", "amount_total": amount,
                       "currency": currency.to_lowercase()})
                .to_string(),
            )
        }
        ("GET", p) if p.starts_with("/v1/checkout/sessions/") => {
            let id = session(p);
            match g.sessions.get(&id) {
                Some(s) => (
                    200,
                    json!({"id": id, "status": s.status, "payment_status": s.payment_status,
                           "amount_total": s.amount, "currency": s.currency.to_lowercase(),
                           "payment_intent": s.pi})
                    .to_string(),
                ),
                None => err(404, "No such checkout session"),
            }
        }
        ("POST", p) if p.ends_with("/expire") => {
            let id = session(p.trim_end_matches("/expire"));
            match g.sessions.get_mut(&id) {
                Some(s) if s.status == "open" => {
                    s.status = "expired";
                    (200, json!({"id": id, "status": "expired"}).to_string())
                }
                _ => err(400, "The Checkout Session is not open"),
            }
        }
        ("POST", "/v1/refunds") => {
            let key = idempotency_key.unwrap_or_default();
            if let Some((id, amount)) = g.refunds.get(&key) {
                return (
                    200,
                    json!({"id": id, "status": "succeeded", "amount": amount}).to_string(),
                );
            }
            g.n += 1;
            let id = format!("re_test_{}", g.n);
            let amount = value("amount").parse::<i64>().unwrap_or(0);
            g.refunds.insert(key, (id.clone(), amount));
            (
                200,
                json!({"id": id, "status": "succeeded", "amount": amount}).to_string(),
            )
        }
        _ => err(404, "Unrecognized request URL"),
    }
}

// ---- the shop ---------------------------------------------------------------------------------

pub struct Env {
    pub store: Store,
    pub d: Arc<Dispatcher>,
    pub inst: Arc<Installer>,
    pub site: Site,
    pub pay: Arc<Payments>,
    pub stand: Stand,
}

static N: AtomicUsize = AtomicUsize::new(1);

/// The seeded demo shop with Stripe (the stand-in) connected and `methods` offered.
pub fn env(methods: &str) -> Env {
    let store = Store::new();
    let d = Arc::new(Dispatcher::new());
    base::register(&d, &store);
    product::register(&d, &store);
    let inst = Installer::new(
        store.clone(),
        &d,
        vec![base::module(), product::module()],
        Arc::new(Bundled),
    );
    for id in ["website", "ecommerce"] {
        inst.install(&Bundled.fetch(id).unwrap(), "marketplace", "test")
            .unwrap();
    }
    obop_site::seed::seed(&store, &d).unwrap();
    inst.set_settings(
        &json!({"site": {"payment_methods": methods,
            "payment_instructions": "Pay to IBAN DE00 0000 0000 0000 0000 00.",
            "base_url": "https://shop.example"}})
        .to_string(),
    )
    .unwrap();
    let stand = Stand::start();
    let pay = Payments::new(
        store.backend(),
        d.clone(),
        Client::new(ClientConfig {
            allow_loopback: true,
            ..ClientConfig::default()
        }),
        Arc::new(StaticKeys(Some(StripeKeys {
            api_key: KEY.into(),
            signing_secret: SECRET.into(),
        }))),
        Config {
            demo: false,
            stripe_base: stand.base(),
            stripe_hosts: vec!["127.0.0.1".into()],
        },
    );
    pay.install();
    let site = Site::new(
        PublicApi::new(d.clone(), store.clone()),
        SiteConfig {
            settings_ttl: std::time::Duration::ZERO,
            ..SiteConfig::default()
        },
    )
    .with_payments(pay.clone() as Arc<dyn PaymentPort>);
    Env {
        store,
        d,
        inst,
        site,
        pay,
        stand,
    }
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

impl Env {
    fn req(&self, method: &str, path: &str) -> Req {
        let mut r = Req::new(method, path)
            .with_header("host", "shop.test")
            .with_header("accept-language", "en");
        r.client = "203.0.113.7".into();
        r
    }

    pub fn get(&self, path: &str) -> Resp {
        self.site.handle(&self.req("GET", path))
    }

    pub fn post(&self, path: &str, fields: &[(&str, &str)], from: &str) -> Resp {
        let mut all: Vec<(&str, &str)> = vec![("csrf", CSRF)];
        all.extend_from_slice(fields);
        let body = all
            .iter()
            .map(|(k, v)| format!("{}={}", enc(k), enc(v)))
            .collect::<Vec<_>>()
            .join("&");
        let mut r = self
            .req("POST", path)
            .with_header("cookie", &format!("obop_csrf={CSRF}"))
            .with_header("origin", "http://shop.test")
            .with_header("content-type", "application/x-www-form-urlencoded")
            .with_body(&body);
        r.client = from.into();
        self.site.handle(&r)
    }

    pub fn set(&self, model: &str, id: &str, fields: &[(&str, J)]) {
        let f = Fields::from_iter(fields.iter().map(|(k, v)| (k.to_string(), v.clone())));
        assert!(
            self.store.backend().update(model, id, &f).unwrap(),
            "{model} {id}"
        );
    }

    pub fn record(&self, model: &str, id: &str) -> Fields {
        self.store.backend().get(model, id).unwrap().unwrap()
    }

    pub fn list(&self, model: &str) -> Vec<(String, Fields)> {
        self.store.backend().list(model).unwrap()
    }

    pub fn listing(&self, slug: &str) -> String {
        self.list(LISTING)
            .into_iter()
            .find(|(_, f)| f["slug"] == slug)
            .map(|(id, _)| id)
            .unwrap()
    }

    pub fn stock(&self, slug: &str) -> i64 {
        self.record(LISTING, &self.listing(slug))["stock_quantity"]
            .as_i64()
            .unwrap()
    }

    /// The first seeded delivery method, `Standard delivery`.
    pub fn standard(&self) -> String {
        self.list(SHIPPING)
            .into_iter()
            .find(|(_, f)| f["name"] == "Standard delivery")
            .map(|(id, _)| id)
            .unwrap()
    }

    /// Delivery costs nothing and has no free-from limit, so it is valid in every currency.
    pub fn free_delivery(&self) {
        for (id, _) in self.list(SHIPPING) {
            self.set(
                SHIPPING,
                &id,
                &[("price", json!(0)), ("free_over", J::Null)],
            );
        }
    }

    /// The checkout form posted for `qty` of one listing with `method`, from a fresh address.
    pub fn buy(&self, slug: &str, qty: &str, method: &str, extra: &[(&str, &str)]) -> Resp {
        let l = self.listing(slug);
        self.buy_cart(&[(&l, qty)], method, extra)
    }

    pub fn buy_cart(&self, lines: &[(&str, &str)], method: &str, extra: &[(&str, &str)]) -> Resp {
        let n = N.fetch_add(1, Ordering::Relaxed);
        let ship = self.standard();
        let idem = format!("{n:032x}");
        let email = format!("buyer{n}@example.test");
        let mut f: Vec<(&str, &str)> = vec![
            ("customer_name", "Test Buyer"),
            ("customer_email", &email),
            ("shipping_address", "1 Example Street\n00000 Testville"),
            ("idem", &idem),
            ("shipping_method_id", &ship),
            ("payment_method", method),
        ];
        for (id, qty) in lines {
            f.push(("id", id));
            f.push(("qty", qty));
        }
        f.extend_from_slice(extra);
        self.post(
            "/shop/checkout",
            &f,
            &format!("10.30.{}.{}", n / 250, n % 250),
        )
    }

    pub fn orders(&self) -> Vec<(String, Fields)> {
        self.list(ORDER)
    }

    pub fn last_order(&self) -> (String, Fields) {
        self.orders().pop().expect("an order")
    }

    pub fn order_state(&self, id: &str) -> String {
        self.record(ORDER, id)["state"]
            .as_str()
            .unwrap()
            .to_string()
    }

    pub fn payment_of(&self, order: &str) -> Fields {
        self.list(PAYMENT)
            .into_iter()
            .map(|(_, p)| p)
            .find(|p| p["order_id"] == order)
            .expect("a payment")
    }

    pub fn payment_of_id(&self, order: &str) -> String {
        self.list(PAYMENT)
            .into_iter()
            .find(|(_, p)| p["order_id"] == order)
            .expect("a payment")
            .0
    }

    pub fn token(&self, order: &str) -> String {
        self.record(ORDER, order)["access_token"]
            .as_str()
            .unwrap()
            .to_string()
    }

    pub fn manager(&self) -> Principal {
        Principal::user("mia", &["ecommerce.user", "ecommerce.manager"])
    }

    pub fn command(&self, p: &Principal, cmd: &str, input: Value) -> Result<Value, CallError> {
        self.d
            .call(Surface::Rest, p, &mut Vault::new(), cmd, &input)
            .map(|r| r.value)
    }

    pub fn act(&self, p: &Principal, cmd: &str, id: &str) -> Result<(), CallError> {
        self.command(p, cmd, Value::map([("id", Value::text(id))]))
            .map(|_| ())
    }

    /// A notification about the session `sid`, signed as Stripe signs it, with the amount and
    /// currency Stripe holds for it.
    pub fn told(&self, event: &str, kind: &str, sid: &str, payment_status: &str) -> HookReply {
        let s = self.stand.session(sid);
        let body = json!({"id": event, "type": kind, "data": {"object": {
            "id": sid, "payment_status": payment_status, "amount_total": s.amount,
            "currency": s.currency.to_lowercase()}}})
        .to_string();
        let ts = now();
        let sig = format!(
            "t={ts},v1={}",
            stripe_signature(SECRET, ts, body.as_bytes())
        );
        self.pay.handle_webhook(
            "stripe",
            &|k| (k == "stripe-signature").then(|| sig.clone()),
            body.as_bytes(),
        )
    }
}

/// A phone that changes network between the first try and the second sends the same form from
/// another address: it is still one order, and the second try is sent to it.
#[test]
fn a_form_sent_again_from_another_address_makes_no_second_order() {
    let e = env("manual");
    let before = e.stock("stoneware-teapot");
    let listing = e.listing("stoneware-teapot");
    let ship = e.standard();
    let form: Vec<(&str, &str)> = vec![
        ("customer_name", "Test Buyer"),
        ("customer_email", "again@example.test"),
        ("shipping_address", "1 Example Street\n00000 Testville"),
        ("idem", "00000000000000000000000000000abc"),
        ("shipping_method_id", &ship),
        ("payment_method", "manual"),
        ("id", &listing),
        ("qty", "1"),
    ];
    let first = e.post("/shop/checkout", &form, "203.0.113.7");
    assert_eq!(first.status, 303, "{}", first.body_str());
    let second = e.post("/shop/checkout", &form, "198.51.100.9");
    let to = |r: &Resp| {
        r.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("location"))
            .map(|(_, v)| v.clone())
    };
    assert_eq!((second.status, to(&second)), (303, to(&first)));
    assert_eq!(e.orders().len(), 1);
    assert_eq!(e.stock("stoneware-teapot"), before - 1);
}

/// The checkout page as it comes back for a form without a name: the cart with its button.
fn checkout_page(e: &Env, lang: &str) -> String {
    let listing = e.listing("stoneware-teapot");
    let r = e.post(
        "/shop/checkout",
        &[("lang", lang), ("id", &listing), ("qty", "1")],
        "203.0.113.7",
    );
    let page = r.body_str().to_string();
    assert!(page.contains("name=\"customer_name\""), "{page}");
    page
}

#[test]
fn the_order_button_says_it_obliges_to_pay_in_every_language() {
    let e = env("manual");
    for (lang, words) in [
        ("en", "Order with obligation to pay"),
        ("de", "Zahlungspflichtig bestellen"),
        ("fr", "Commander avec obligation de paiement"),
        ("pl", "Zamawiam z obowiązkiem zapłaty"),
        ("fi", "Tilaa maksuvelvollisuudella"),
        ("sv", "Beställ med betalningsskyldighet"),
        ("es", "Pedido con obligación de pago"),
    ] {
        let page = checkout_page(&e, lang);
        let button = page.split("type=\"submit\"").last().unwrap();
        assert!(
            button.contains(&format!(">{words}</button>")),
            "{lang}: {button}"
        );
    }
}

#[test]
fn the_terms_the_privacy_policy_and_the_withdrawal_are_linked_above_the_button() {
    let e = env("manual");
    assert!(!checkout_page(&e, "en").contains("class=\"legal\""));
    e.inst
        .set_settings(
            &json!({"site": {"payment_methods": "manual", "terms_url": "/terms",
                "privacy_url": "https://legal.example/privacy",
                "withdrawal_url": "javascript:alert(1)"}})
            .to_string(),
        )
        .unwrap();
    let page = checkout_page(&e, "en");
    let button = page
        .find(">Order with obligation to pay</button>")
        .expect("the button");
    let (_, legal) = page[..button]
        .split_once("class=\"legal\"")
        .expect("the links stand above the button");
    for link in [
        "href=\"/terms\" target=\"_blank\" rel=\"noopener\">Terms and conditions</a>",
        "href=\"https://legal.example/privacy\" target=\"_blank\" rel=\"noopener\">Privacy policy</a>",
    ] {
        assert!(legal.contains(link), "{link}: {legal}");
    }
    assert!(
        !page.contains("javascript:alert"),
        "an unsafe address is left out"
    );
}

#[test]
fn a_menu_entry_can_stand_in_the_footer_instead_of_the_menu() {
    let e = env("manual");
    for (id, _) in e.list("website_menu_item") {
        e.set("website_menu_item", &id, &[("visible", json!(false))]);
    }
    let manager = Principal::user("wim", &["website.user", "website.manager"]);
    let entry = |label: &str, url: &str, placement: &str| {
        e.command(
            &manager,
            "website_menu_item.create",
            Value::map([
                ("label", Value::text(label)),
                ("url", Value::text(url)),
                ("placement", Value::text(placement)),
            ]),
        )
        .unwrap_or_else(|x| panic!("{label}: {x:?}"));
    };
    let parts = |e: &Env| {
        let page = e.get("/shop").body_str().to_string();
        let nav = page.split("<nav class=\"main\"").nth(1).unwrap();
        let nav = nav.split("</nav>").next().unwrap().to_string();
        let footer = page.split("<footer").nth(1).unwrap().to_string();
        (nav, footer)
    };
    entry("Our terms", "/terms", "footer");
    let (nav, footer) = parts(&e);
    assert!(footer.contains(">Our terms</a>"), "{footer}");
    assert!(!nav.contains("Our terms"), "{nav}");
    assert!(
        nav.contains(">Shop</a>"),
        "the menu of a shop without entries stays: {nav}"
    );
    entry("Journal", "/blog", "menu");
    let (nav, footer) = parts(&e);
    assert!(nav.contains(">Journal</a>") && !footer.contains(">Journal</a>"));
    assert!(footer.contains(">Our terms</a>") && !nav.contains("Our terms"));
}
