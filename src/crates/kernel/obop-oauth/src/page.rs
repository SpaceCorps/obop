//! The server-rendered pages of the authorization flow: sign in, second factor, consent, and the
//! error page. Plain HTML and one inline stylesheet. The sign-in and second-factor pages also carry
//! one small inline script for passkeys (WebAuthn needs `navigator.credentials`), a fixed text
//! with nothing of the request in it; the content security policy allows exactly that script and
//! that stylesheet (by hash) and nothing else, lets the page talk only to this origin, and sends
//! forms to this origin and, on the consent page, to the origin the person will be sent back to. Text comes from a catalogue in the seven
//! languages of the site (`en` `de` `fr` `pl` `fi` `sv` `es`); the language is the `lang`
//! parameter, then the `Accept-Language` header, then English. Everything that came from outside
//! (the application's name and address, group names) is escaped.

use crate::flow::{DEFAULT_DAYS, EXPIRY_DAYS, FlowCtx, MAX_DAYS, is_admin_like};
use crate::redirect::RedirectForm;
use crate::util::b64std;
use obop_brand::logo::logo_url;
use obop_commands::brand::Shown;
use sha2::{Digest, Sha256};

pub const LANGS: [&str; 7] = ["en", "de", "fr", "pl", "fi", "sv", "es"];

/// A finished page and the content security policy to send with it.
pub struct Rendered {
    pub html: String,
    pub csp: String,
}

/// `lang` parameter, then `Accept-Language` (q-values honoured), then `en`.
pub fn pick_lang(param: Option<&str>, accept: Option<&str>) -> &'static str {
    let known = |tag: &str| {
        let primary = tag
            .split(['-', '_'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        LANGS.into_iter().find(|l| *l == primary)
    };
    if let Some(l) = param.and_then(known) {
        return l;
    }
    let mut best: Option<(f32, usize, &'static str)> = None;
    for (i, part) in accept.unwrap_or("").split(',').enumerate() {
        let mut it = part.split(';');
        let tag = it.next().unwrap_or("").trim();
        let q = it
            .find_map(|p| {
                p.trim()
                    .strip_prefix("q=")
                    .and_then(|v| v.parse::<f32>().ok())
            })
            .unwrap_or(1.0);
        if q <= 0.0 {
            continue;
        }
        if let Some(l) = known(tag)
            && best.is_none_or(|(bq, bi, _)| q > bq || (q == bq && i < bi))
        {
            best = Some((q, i, l));
        }
    }
    best.map_or("en", |(_, _, l)| l)
}

fn lang_idx(lang: &str) -> usize {
    LANGS.iter().position(|l| *l == lang).unwrap_or(0)
}

/// The text for `key`; `{name}` placeholders are replaced by the (already plain) `args`.
pub fn t(lang: &str, key: &str) -> &'static str {
    match CATALOGUE.iter().find(|(k, _)| *k == key) {
        Some((_, cols)) if !cols[lang_idx(lang)].is_empty() => cols[lang_idx(lang)],
        Some((_, cols)) => cols[0],
        None => "",
    }
}

fn tf(lang: &str, key: &str, args: &[(&str, &str)]) -> String {
    let mut s = esc(t(lang, key));
    for (k, v) in args {
        s = s.replace(&format!("{{{k}}}"), &format!("<strong>{}</strong>", esc(v)));
    }
    s
}

pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

const CSS: &str = r#"
:root{--bg:#f6f7f9;--card:#fff;--fg:#14181f;--muted:#4b5565;--line:#d5dae2;--accent:#1d4ed8;--accent-fg:#fff;--danger:#b42318;--danger-bg:#fef3f2;--warn-bg:#fffaeb;--warn-line:#f2c86b;color-scheme:light dark}
@media (prefers-color-scheme:dark){:root{--bg:#0e1116;--card:#171b22;--fg:#eceff4;--muted:#a3adbd;--line:#2c3341;--accent:#6ea0ff;--accent-fg:#0b1020;--danger:#ff8f85;--danger-bg:#3a1713;--warn-bg:#2b2210;--warn-line:#7a5d17}}
*{box-sizing:border-box}
body{margin:0;background:var(--bg);color:var(--fg);font:16px/1.5 system-ui,-apple-system,"Segoe UI",Roboto,sans-serif}
main{max-width:34rem;margin:0 auto;padding:24px 16px 48px}
.brand{font-weight:700;letter-spacing:.02em;margin:0 0 16px}
.card{background:var(--card);border:1px solid var(--line);border-radius:12px;padding:20px}
h1{font-size:1.35rem;line-height:1.3;margin:0 0 12px}
h2{font-size:1rem;margin:20px 0 6px}
p{margin:8px 0}
.muted{color:var(--muted)}
.notice{border:1px solid var(--warn-line);background:var(--warn-bg);border-radius:8px;padding:10px 12px;margin:12px 0}
.error{border:1px solid var(--danger);background:var(--danger-bg);color:var(--danger);border-radius:8px;padding:10px 12px;margin:12px 0}
label{display:block;font-weight:600;margin:12px 0 4px}
input[type=text],input[type=password],select{width:100%;font:inherit;color:var(--fg);background:var(--bg);border:1px solid var(--line);border-radius:8px;padding:10px 12px;min-height:44px}
fieldset{border:1px solid var(--line);border-radius:8px;margin:12px 0;padding:8px 12px 12px}
legend{font-weight:600;padding:0 6px}
.opt{display:flex;gap:10px;align-items:flex-start;font-weight:400;margin:8px 0;min-height:32px}
.opt input{margin-top:5px;width:20px;height:20px;flex:none}
.tag{font-size:.8rem;border:1px solid var(--warn-line);background:var(--warn-bg);border-radius:999px;padding:0 8px;margin-left:6px}
ul{padding-left:1.2rem;margin:8px 0}
li{margin:4px 0}
.row{display:flex;gap:12px;margin-top:20px;flex-wrap:wrap}
button{font:inherit;font-weight:600;border-radius:8px;border:1px solid var(--line);background:var(--card);color:var(--fg);padding:10px 18px;min-height:44px;cursor:pointer}
button.primary{background:var(--accent);border-color:var(--accent);color:var(--accent-fg)}
button.link{border:0;background:none;color:var(--accent);padding:4px 0;min-height:32px;text-decoration:underline;font-weight:400}
a.btn{display:block;box-sizing:border-box;text-align:center;text-decoration:none;font-weight:600;border-radius:8px;border:1px solid var(--line);background:var(--card);color:var(--fg);padding:10px 18px;min-height:44px}
button:focus-visible,input:focus-visible,select:focus-visible,a.btn:focus-visible{outline:3px solid var(--accent);outline-offset:2px}
.row button,.row a.btn{flex:1 1 8rem}
code{overflow-wrap:anywhere}
"#;

/// The passkey step of the sign-in pages: ask `data-options` for a challenge, let the browser
/// answer it (`navigator.credentials.get`), and post the answer with the page's own form. It holds
/// nothing of the request: the flow id, the CSRF token and the texts are in the form. On the first
/// step (no `mfa_token`) it also offers the passkeys of this site in the autofill of the username
/// field (conditional mediation, E7c) while the page is open, and the button sends the name typed
/// there, if any, so that a key that does not keep the name is asked for (username-first). The
/// button ends the autofill offer first: a browser has one request waiting at a time. A page that
/// shows an error (a passkey or password that was just refused) makes no offer, so that a key the
/// browser answers with at once cannot post the same refusal again and again. Nor does a page
/// reached by an IP address: passkeys need a host name, and the server refuses the challenge.
pub const PASSKEY_JS: &str = r#"(function(){
var f=document.getElementById('pk');
if(!f||!window.PublicKeyCredential||!navigator.credentials){return;}
function d(s){s=s.replace(/-/g,'+').replace(/_/g,'/');while(s.length%4){s+='=';}var b=atob(s),a=new Uint8Array(b.length);for(var i=0;i<b.length;i++){a[i]=b.charCodeAt(i);}return a.buffer;}
function e(b){var a=new Uint8Array(b),s='';for(var i=0;i<a.length;i++){s+=String.fromCharCode(a[i]);}return btoa(s).replace(/\+/g,'-').replace(/\//g,'_').replace(/=+$/,'');}
var btn=document.getElementById('pkbtn'),err=document.getElementById('pkerr'),u=f.elements.mfa_token?null:document.getElementById('u'),ac=null;
f.hidden=false;
function fail(){err.hidden=false;btn.disabled=false;}
function opts(name){var body=new URLSearchParams();
['flow','csrf','mfa_token'].forEach(function(n){var i=f.elements[n];if(i){body.set(n,i.value);}});
if(name){body.set('username',name);}
return fetch(f.dataset.options,{method:'POST',body:body,credentials:'same-origin',headers:{'Accept':'application/json'}})
.then(function(r){if(!r.ok){throw 0;}return r.json();})
.then(function(o){var p=o.publicKey;p.challenge=d(p.challenge);p.allowCredentials=(p.allowCredentials||[]).map(function(c){c.id=d(c.id);return c;});return p;});}
function send(c){var r=c.response;f.elements.credential.value=JSON.stringify({id:c.id,rawId:e(c.rawId),type:c.type,clientExtensionResults:c.getClientExtensionResults?c.getClientExtensionResults():{},response:{clientDataJSON:e(r.clientDataJSON),authenticatorData:e(r.authenticatorData),signature:e(r.signature),userHandle:r.userHandle?e(r.userHandle):null}});f.submit();}
if(u&&!/^[\d.]+$|^\[|:/.test(location.hostname)&&!document.querySelector('.error[role=alert]:not([hidden])')&&window.AbortController&&PublicKeyCredential.isConditionalMediationAvailable){
PublicKeyCredential.isConditionalMediationAvailable().then(function(ok){if(!ok){return;}
var a=new AbortController();ac=a;return opts('').then(function(p){if(a.signal.aborted){return;}return navigator.credentials.get({publicKey:p,mediation:'conditional',signal:a.signal}).then(function(c){if(c){send(c);}});});})
.catch(function(){});}
btn.addEventListener('click',function(){
err.hidden=true;btn.disabled=true;
if(ac){ac.abort();ac=null;}
opts(u?u.value.trim():'')
.then(function(p){return navigator.credentials.get({publicKey:p});})
.then(send)
.catch(fail);
});
})();"#;

fn csp(form_action: &str, script: bool, brand: &Shown) -> String {
    let hash = b64std(&Sha256::digest(CSS.as_bytes()));
    let scripts = if script {
        format!(
            "script-src 'sha256-{}'; connect-src 'self'; ",
            b64std(&Sha256::digest(PASSKEY_JS.as_bytes()))
        )
    } else {
        String::new()
    };
    let img = img_src(brand);
    format!(
        "default-src 'none'; style-src 'sha256-{hash}'; {scripts}form-action 'self'{form_action}; frame-ancestors 'none'; base-uri 'none'{img}"
    )
}

/// The size, in pixels, that the template writes on the root of the inline logo (`width` and
/// `height`; the stored artwork has neither, and the bytes of the logo route carry neither). A
/// proposal of the spec (section 8): a constant of the template, not stored and not CSS.
const LOGO_SIZE: u32 = 28;

/// Whether the page links the tab icon, and so whether its policy allows an image from this origin:
/// one predicate for both, so the link and the directive are never apart. A brand that is set
/// always has a logo (the artwork or the generated tile) and so a version.
fn with_icon(brand: &Shown) -> bool {
    brand.is_set() && !brand.v().is_empty()
}

/// The directive that ends the policy of a page that links the tab icon: an image from this origin
/// and nothing else, with the `; ` that joins it to the directive before it. With no brand it is the
/// empty text, and the policy is the one it always was. The signer's page (`obop-http`, `sign_page`)
/// ends its own policy with this too, so that the two pages follow one predicate (spec section 8).
pub fn img_src(brand: &Shown) -> &'static str {
    if with_icon(brand) {
        "; img-src 'self'"
    } else {
        ""
    }
}

/// The tab icon: the logo route, with the version of the logo in the address so that a new logo is a
/// new address. No brand: no link, and the browser asks for `/favicon.ico` as before. Shared with the
/// signer's page.
pub fn icon_link(brand: &Shown) -> String {
    if with_icon(brand) {
        format!(
            "<link rel=\"icon\" href=\"{}\" type=\"image/svg+xml\">",
            esc(&logo_url(brand.v()))
        )
    } else {
        String::new()
    }
}

/// The line above the card. With a brand: the inline logo (written by the server from the artwork
/// the reader accepted, never from the stored text), then the title of the language or else the
/// name, escaped. With none: the default name alone, as the page has always shown it. The logo is
/// decoration, since the name follows it, so a screen reader skips it. Shared with the signer's
/// page, which shows the same line in every state (spec section 6, OT-01).
pub fn brand_line(brand: &Shown, lang: &str) -> String {
    let name = esc(brand.brand().title(lang));
    match brand.logo() {
        Some(logo) if brand.is_set() => format!(
            "<p class=\"brand\"><span aria-hidden=\"true\">{}</span> {name}</p>",
            logo.inline(LOGO_SIZE)
        ),
        _ => format!("<p class=\"brand\">{name}</p>"),
    }
}

/// The five texts that name the product, and the neutral twin of each (spec section 7). A brand that
/// is set takes the twin in every language: a name is never inserted into a sentence, because
/// German, Finnish and Swedish attach it to compounds and case endings. No brand: the key itself.
const TWINS: [(&str, &str); 5] = [
    ("login.lead", "login.lead.neutral"),
    ("consent.who_body", "consent.who_body.neutral"),
    ("consent.f2", "consent.f2.neutral"),
    ("consent.who_body_mobile", "consent.who_body_mobile.neutral"),
    (
        "consent.who_body_mobile_loopback",
        "consent.who_body_mobile_loopback.neutral",
    ),
];

/// The key to show for `key`: its neutral twin when a brand is set and the text names the product.
fn wording(brand: &Shown, key: &'static str) -> &'static str {
    if !brand.brand().neutral() {
        return key;
    }
    TWINS
        .iter()
        .find(|(base, _)| *base == key)
        .map_or(key, |(_, twin)| *twin)
}

fn shell(lang: &str, title: &str, body: &str, form_action: &str, brand: &Shown) -> Rendered {
    shell_with(lang, title, body, form_action, false, brand)
}

fn shell_with(
    lang: &str,
    title: &str,
    body: &str,
    form_action: &str,
    script: bool,
    brand: &Shown,
) -> Rendered {
    let script_tag = if script {
        format!("<script>{PASSKEY_JS}</script>")
    } else {
        String::new()
    };
    let html = format!(
        "<!doctype html>\n<html lang=\"{lang}\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<meta name=\"color-scheme\" content=\"light dark\"><meta name=\"referrer\" content=\"same-origin\">\
<meta name=\"robots\" content=\"noindex,nofollow\"><title>{title}</title>{icon}<style>{CSS}</style></head>\
<body><main>{line}<div class=\"card\">{body}</div></main>{script_tag}</body></html>\n",
        title = esc(title),
        icon = icon_link(brand),
        line = brand_line(brand, lang),
    );
    Rendered {
        html,
        csp: csp(form_action, script, brand),
    }
}

/// The passkey button of a sign-in page: hidden until the script finds the browser can do
/// WebAuthn. `mfa_token` makes it the second step.
fn passkey_form(ctx: &FlowCtx, mfa_token: Option<&str>, button_key: &str) -> String {
    let l = ctx.lang.as_str();
    let token = mfa_token.map_or_else(String::new, |t| {
        format!(
            "<input type=\"hidden\" name=\"mfa_token\" value=\"{}\">",
            esc(t)
        )
    });
    format!(
        "<form id=\"pk\" method=\"post\" action=\"/oauth/authorize/passkey\" data-options=\"/oauth/authorize/passkey/options\" hidden>{hidden}{token}\
<input type=\"hidden\" name=\"credential\" value=\"\"><p class=\"muted\">{or}</p>\
<p id=\"pkerr\" class=\"error\" role=\"alert\" hidden><strong>{label}:</strong> {msg}</p>\
<div class=\"row\"><button id=\"pkbtn\" type=\"button\">{button}</button></div></form>",
        hidden = hidden(ctx),
        or = esc(t(l, "pk.or")),
        label = esc(t(l, "err.label")),
        msg = esc(t(l, "err.passkey_browser")),
        button = esc(t(l, button_key)),
    )
}

fn error_box(lang: &str, key: Option<&str>) -> String {
    match key {
        Some(k) => format!(
            "<p class=\"error\" role=\"alert\"><strong>{}:</strong> {}</p>",
            esc(t(lang, "err.label")),
            esc(t(lang, k))
        ),
        None => String::new(),
    }
}

fn hidden(ctx: &FlowCtx) -> String {
    format!(
        "<input type=\"hidden\" name=\"flow\" value=\"{}\"><input type=\"hidden\" name=\"csrf\" value=\"{}\">",
        esc(&ctx.id),
        esc(&ctx.csrf)
    )
}

/// A page that ends the flow: the request cannot be continued. It is the page of an instance with
/// no brand set, for the golden pins (`golden_tests.rs`) and no one else: it is compiled for this
/// crate's tests only, so that a handler cannot fall back to it. A handler that has read the brand
/// uses [`error_page_with`].
#[cfg(test)]
pub fn error_page(lang: &str, key: &str) -> Rendered {
    error_page_with(&Shown::not_set(None), lang, key)
}

/// [`error_page`] for the brand that the handler read at the start of its request.
pub fn error_page_with(brand: &Shown, lang: &str, key: &str) -> Rendered {
    let body = format!(
        "<h1>{}</h1><p>{}</p>",
        esc(t(lang, "err.title")),
        esc(t(lang, key))
    );
    shell(lang, t(lang, "err.title"), &body, "", brand)
}

pub fn login_page(ctx: &FlowCtx, error: Option<&str>) -> Rendered {
    let l = ctx.lang.as_str();
    // The Microsoft step (a mobile app's sign-in, when the instance has a provider): a plain
    // link, because the policy of the page sends forms to this origin only and a link needs no
    // script. It goes first: for a person whose account signs in with Microsoft only it is the
    // only way in, and a person who has a password finds the form below it.
    let microsoft = if ctx.microsoft {
        format!(
            "<div class=\"row\"><a class=\"btn\" href=\"/oauth/authorize/microsoft?flow={id}\">{button}</a></div>\
<p class=\"muted\">{note}</p><p class=\"muted\">{or}</p>",
            id = esc(&ctx.id),
            button = esc(t(l, "ms.button")),
            note = esc(t(l, "ms.note")),
            or = esc(t(l, "pk.or")),
        )
    } else {
        String::new()
    };
    // The operator's message under the lead: plain text, escaped, in the language of the page or
    // else in English, and nothing at all when none is set.
    let message = ctx.brand.brand().message(l).map_or_else(String::new, |m| {
        format!("<p class=\"muted\">{}</p>", esc(m))
    });
    let body = format!(
        "<h1>{h1}</h1><p>{lead}</p>{message}{err}{microsoft}\
<form method=\"post\" action=\"/oauth/authorize/login\">{hidden}\
<label for=\"u\">{user}</label><input id=\"u\" name=\"username\" type=\"text\" autocomplete=\"username webauthn\" autocapitalize=\"none\" spellcheck=\"false\" required autofocus>\
<label for=\"p\">{pw}</label><input id=\"p\" name=\"password\" type=\"password\" autocomplete=\"current-password\" required>\
<div class=\"row\"><button class=\"primary\" type=\"submit\">{submit}</button></div></form>{pk}",
        h1 = esc(t(l, "login.title")),
        lead = tf(
            l,
            wording(&ctx.brand, "login.lead"),
            &[("app", &ctx.client_name)]
        ),
        err = error_box(l, error),
        hidden = hidden(ctx),
        user = esc(t(l, "login.user")),
        pw = esc(t(l, "login.password")),
        submit = esc(t(l, "login.submit")),
        pk = passkey_form(ctx, None, "login.passkey"),
    );
    shell_with(l, t(l, "login.title"), &body, "", true, &ctx.brand)
}

pub fn mfa_page(ctx: &FlowCtx, mfa_token: &str, error: Option<&str>, passkey: bool) -> Rendered {
    let l = ctx.lang.as_str();
    let body = format!(
        "<h1>{h1}</h1><p>{lead}</p>{err}\
<form method=\"post\" action=\"/oauth/authorize/mfa\">{hidden}<input type=\"hidden\" name=\"mfa_token\" value=\"{tok}\">\
<label for=\"c\">{code}</label><input id=\"c\" name=\"code\" type=\"text\" inputmode=\"numeric\" autocomplete=\"one-time-code\" autocapitalize=\"none\" spellcheck=\"false\" required autofocus>\
<div class=\"row\"><button class=\"primary\" type=\"submit\">{submit}</button></div></form>{pk}",
        h1 = esc(t(l, "mfa.title")),
        lead = esc(t(l, "mfa.lead")),
        err = error_box(l, error),
        hidden = hidden(ctx),
        tok = esc(mfa_token),
        code = esc(t(l, "mfa.code")),
        submit = esc(t(l, "mfa.submit")),
        pk = if passkey {
            passkey_form(ctx, Some(mfa_token), "mfa.passkey")
        } else {
            String::new()
        },
    );
    shell_with(l, t(l, "mfa.title"), &body, "", passkey, &ctx.brand)
}

pub fn consent_page(ctx: &FlowCtx, error: Option<&str>) -> Rendered {
    let l = ctx.lang.as_str();
    let user = ctx.user.as_deref().unwrap_or("");
    // A mobile app is told so, with a sentence of its own about where the result goes: to the app
    // on this phone that registered the scheme, or to a program on this computer.
    let (who_key, f1, f2, f3) = if ctx.class.is_mobile() {
        (
            match ctx.redirect_form {
                RedirectForm::Loopback => "consent.who_body_mobile_loopback",
                _ => "consent.who_body_mobile",
            },
            "consent.f1_mobile",
            "consent.f2_mobile",
            "consent.f3_mobile",
        )
    } else {
        ("consent.who_body", "consent.f1", "consent.f2", "consent.f3")
    };
    // With a brand set the sentences that name the product use their neutral twins. Every twin keeps
    // the claim that this instance cannot verify who runs or made the application.
    let (who_key, f2) = (wording(&ctx.brand, who_key), wording(&ctx.brand, f2));
    // A client that registered under the name of this instance (its name, its slug or one of its
    // titles, after the fold of the spec, section 10) gets one more fixed sentence in the box. The
    // sentence is never read from the record, and nothing of the record is put in the sentence that
    // names the client.
    let same_name = if ctx.brand.brand().matches_client(&ctx.client_name) {
        format!("<p>{}</p>", esc(t(l, "consent.same_name")))
    } else {
        String::new()
    };
    let mut groups = String::new();
    for g in &ctx.groups {
        let checked = if ctx.preselected.contains(g) {
            " checked"
        } else {
            ""
        };
        let tag = if is_admin_like(g) {
            format!(
                "<span class=\"tag\">{}</span>",
                esc(t(l, "consent.admin_tag"))
            )
        } else {
            String::new()
        };
        groups.push_str(&format!(
            "<label class=\"opt\"><input type=\"checkbox\" name=\"group\" value=\"{g}\"{checked}><span><code>{g}</code>{tag}</span></label>",
            g = esc(g)
        ));
    }
    if ctx.groups.is_empty() {
        let none = if ctx.class.is_mobile() {
            "consent.mobile_none"
        } else {
            "consent.no_groups"
        };
        groups.push_str(&format!("<p class=\"muted\">{}</p>", esc(t(l, none))));
    }
    let mut days = String::new();
    // Up to what this account may hand over (a Microsoft-only account on a phone: 30 days).
    for d in EXPIRY_DAYS.into_iter().filter(|d| *d <= ctx.max_days) {
        let key = format!("consent.d{d}");
        let sel = if d == DEFAULT_DAYS { " selected" } else { "" };
        days.push_str(&format!(
            "<option value=\"{d}\"{sel}>{}</option>",
            esc(t(l, &key))
        ));
    }
    // A Microsoft-only account on a phone is told why the longest period is shorter.
    let cap = if ctx.max_days < MAX_DAYS {
        format!(
            "<p class=\"muted\">{}</p>",
            tf(l, "consent.cap", &[("days", &ctx.max_days.to_string())])
        )
    } else {
        String::new()
    };
    let body = format!(
        "<h1>{h1}</h1>\
<p class=\"muted\">{signed}</p>\
<form method=\"post\" action=\"/oauth/authorize/decision\">{hidden}<button class=\"link\" type=\"submit\" name=\"decision\" value=\"switch\" formnovalidate>{switch}</button></form>\
{err}\
<div class=\"notice\"><strong>{who}</strong><p>{who_body}</p>{same_name}</div>\
<form method=\"post\" action=\"/oauth/authorize/decision\">{hidden}\
<fieldset><legend>{glegend}</legend><p class=\"muted\">{ghelp}</p>{groups}</fieldset>\
<label for=\"days\">{expiry}</label><select id=\"days\" name=\"days\">{days}</select>{cap}\
<h2>{facts}</h2><ul><li>{f1}</li><li>{f2}</li><li>{f3}</li></ul>\
<div class=\"row\"><button type=\"submit\" name=\"decision\" value=\"deny\" formnovalidate>{deny}</button>\
<button class=\"primary\" type=\"submit\" name=\"decision\" value=\"allow\">{allow}</button></div></form>",
        h1 = tf(l, "consent.title", &[("app", &ctx.client_name)]),
        signed = tf(l, "consent.signed_in", &[("user", user)]),
        hidden = hidden(ctx),
        switch = esc(t(l, "consent.switch")),
        err = error_box(l, error),
        who = esc(t(l, "consent.who")),
        who_body = tf(
            l,
            who_key,
            &[("app", &ctx.client_name), ("host", &ctx.redirect_host)]
        ),
        same_name = same_name,
        glegend = esc(t(l, "consent.groups")),
        ghelp = esc(t(l, "consent.groups_help")),
        groups = groups,
        expiry = esc(t(l, "consent.expiry")),
        days = days,
        cap = cap,
        facts = esc(t(l, "consent.facts")),
        f1 = esc(t(l, f1)),
        f2 = esc(t(l, f2)),
        f3 = esc(t(l, f3)),
        deny = esc(t(l, "consent.deny")),
        allow = esc(t(l, "consent.allow")),
    );
    let action = if ctx.redirect_origin.is_empty() {
        String::new()
    } else {
        format!(" {}", ctx.redirect_origin)
    };
    shell(
        l,
        &tf_plain(l, "consent.title", &ctx.client_name),
        &body,
        &action,
        &ctx.brand,
    )
}

fn tf_plain(lang: &str, key: &str, app: &str) -> String {
    t(lang, key).replace("{app}", app)
}

/// Text of the pages. One row per key, columns in the order of [`LANGS`]:
/// en, de, fr, pl, fi, sv, es. `{name}` placeholders must appear in every column. The six
/// translations are machine-drafted and await review by native speakers (docs/ISSUES.md D7).
#[rustfmt::skip]
pub const CATALOGUE: &[(&str, [&str; 7])] = &[
    ("err.label", ["Error", "Fehler", "Erreur\u{a0}", "Błąd", "Virhe", "Fel", "Error"]), // fr: the pages write ":" right after the label
    ("err.title", ["This cannot continue", "Der Vorgang kann nicht fortgesetzt werden", "Impossible de continuer", "Nie można kontynuować", "Tätä ei voi jatkaa", "Det går inte att fortsätta", "No se puede continuar"]),
    ("err.client", ["This application is not registered with this instance, or its registration has expired. Start the connection again from the application.", "Diese Anwendung ist bei dieser Instanz nicht registriert, oder ihre Registrierung ist abgelaufen. Starten Sie die Verbindung in der Anwendung erneut.", "Cette application n’est pas enregistrée auprès de cette instance, ou son enregistrement a expiré. Relancez la connexion depuis l’application.", "Ta aplikacja nie jest zarejestrowana w tej instancji albo jej rejestracja wygasła. Rozpocznij łączenie ponownie w aplikacji.", "Tätä sovellusta ei ole rekisteröity tähän instanssiin, tai sen rekisteröinti on vanhentunut. Aloita yhdistäminen uudelleen sovelluksesta.", "Appen är inte registrerad hos den här instansen, eller så har registreringen gått ut. Starta anslutningen igen från appen.", "Esta aplicación no está registrada en esta instancia, o su registro ha caducado. Inicia la conexión de nuevo desde la aplicación."]),
    ("err.redirect", ["The return address of this request is not one the application registered, so it was not followed.", "Die Rücksprungadresse dieser Anfrage gehört nicht zu den registrierten Adressen der Anwendung und wurde daher nicht verwendet.", "L’adresse de retour de cette demande ne fait pas partie de celles que l’application a enregistrées ; elle n’a donc pas été suivie.", "Adres powrotny tego żądania nie jest adresem zarejestrowanym przez aplikację, więc nie został użyty.", "Pyynnön paluuosoite ei ole sovelluksen rekisteröimä, joten sitä ei käytetty.", "Returadressen i begäran är inte en av dem som appen har registrerat, så den användes inte.", "La dirección de retorno de esta solicitud no es una de las que registró la aplicación, así que no se utilizó."]),
    ("err.gone", ["This sign-in expired or was already used. Start the connection again from the application.", "Diese Anmeldung ist abgelaufen oder wurde bereits verwendet. Starten Sie die Verbindung in der Anwendung erneut.", "Cette connexion a expiré ou a déjà été utilisée. Relancez la connexion depuis l’application.", "To logowanie wygasło albo zostało już wykorzystane. Rozpocznij łączenie ponownie w aplikacji.", "Tämä kirjautuminen on vanhentunut tai jo käytetty. Aloita yhdistäminen uudelleen sovelluksesta.", "Den här inloggningen har gått ut eller har redan använts. Starta anslutningen igen från appen.", "Este inicio de sesión ha caducado o ya se usó. Inicia la conexión de nuevo desde la aplicación."]),
    ("err.forbidden", ["This request did not come from the page that started the sign-in, so it was refused. Start again from the application.", "Diese Anfrage stammt nicht von der Seite, auf der die Anmeldung begonnen hat, und wurde abgelehnt. Beginnen Sie in der Anwendung noch einmal.", "Cette requête ne vient pas de la page qui a lancé la connexion ; elle a donc été refusée. Recommencez depuis l’application.", "To żądanie nie pochodzi ze strony, na której zaczęło się logowanie, więc zostało odrzucone. Zacznij od nowa w aplikacji.", "Pyyntö ei tullut kirjautumisen aloittaneelta sivulta, joten se hylättiin. Aloita uudelleen sovelluksesta.", "Begäran kom inte från sidan som startade inloggningen och nekades därför. Börja om från appen.", "Esta solicitud no procede de la página en la que empezó el inicio de sesión, así que se rechazó. Empieza de nuevo desde la aplicación."]),
    ("err.busy", ["Too many attempts. Wait a minute and try again.", "Zu viele Versuche. Warten Sie eine Minute und versuchen Sie es erneut.", "Trop de tentatives. Attendez une minute et réessayez.", "Zbyt wiele prób. Poczekaj minutę i spróbuj ponownie.", "Liian monta yritystä. Odota minuutti ja yritä uudelleen.", "För många försök. Vänta en minut och försök igen.", "Demasiados intentos. Espera un minuto e inténtalo de nuevo."]),
    ("err.login", ["The username or password is not right.", "Benutzername oder Passwort ist nicht richtig.", "Le nom d’utilisateur ou le mot de passe n’est pas correct.", "Nieprawidłowa nazwa użytkownika lub hasło.", "Väärä käyttäjätunnus tai salasana.", "Användarnamnet eller lösenordet stämmer inte.", "El nombre de usuario o la contraseña no son correctos."]),
    ("err.locked", ["Too many wrong attempts. Wait a minute and try again.", "Zu viele Fehlversuche. Warten Sie eine Minute und versuchen Sie es erneut.", "Trop de tentatives incorrectes. Attendez une minute et réessayez.", "Zbyt wiele błędnych prób. Poczekaj minutę i spróbuj ponownie.", "Liian monta virheellistä yritystä. Odota minuutti ja yritä uudelleen.", "För många felaktiga försök. Vänta en minut och försök igen.", "Demasiados intentos fallidos. Espera un minuto e inténtalo de nuevo."]),
    ("err.enrol", ["Your administrator requires two-factor authentication. Sign in to the back office and set it up first, then connect again.", "Ihr Administrator verlangt die Zwei-Faktor-Authentifizierung. Melden Sie sich im Backoffice an, richten Sie sie dort ein und stellen Sie die Verbindung dann erneut her.", "Votre administrateur exige l’authentification à deux facteurs. Connectez-vous d’abord au back-office pour la configurer, puis relancez la connexion.", "Administrator wymaga uwierzytelniania dwuskładnikowego. Najpierw zaloguj się do panelu i je skonfiguruj, a potem połącz aplikację ponownie.", "Ylläpitäjäsi vaatii kaksivaiheisen tunnistautumisen. Kirjaudu hallintaan, ota se ensin käyttöön ja yhdistä sitten uudelleen.", "Din administratör kräver tvåfaktorsautentisering. Logga in i back office och ställ in den först. Anslut sedan igen.", "Tu administrador exige la autenticación en dos pasos. Inicia sesión en el back office y configúrala primero; después, vuelve a conectar la aplicación."]),
    ("err.pwchange", ["You must choose a new password in the back office before you can connect an application.", "Sie müssen im Backoffice ein neues Passwort wählen, bevor Sie eine Anwendung verbinden können.", "Vous devez choisir un nouveau mot de passe dans le back-office avant de pouvoir connecter une application.", "Zanim połączysz aplikację, musisz ustawić nowe hasło w panelu.", "Sinun on valittava uusi salasana hallinnassa, ennen kuin voit yhdistää sovelluksen.", "Du måste välja ett nytt lösenord i back office innan du kan ansluta en app.", "Debes elegir una contraseña nueva en el back office antes de poder conectar una aplicación."]),
    ("err.code", ["That code is not right.", "Dieser Code ist nicht richtig.", "Ce code n’est pas correct.", "Ten kod jest nieprawidłowy.", "Koodi on väärä.", "Koden stämmer inte.", "Ese código no es correcto."]),
    ("err.code_expired", ["The sign-in took too long. Enter your username and password again.", "Die Anmeldung hat zu lange gedauert. Geben Sie Benutzername und Passwort erneut ein.", "La connexion a pris trop de temps. Saisissez à nouveau votre nom d’utilisateur et votre mot de passe.", "Logowanie trwało zbyt długo. Wpisz nazwę użytkownika i hasło ponownie.", "Kirjautuminen kesti liian kauan. Anna käyttäjätunnus ja salasana uudelleen.", "Inloggningen tog för lång tid. Ange användarnamn och lösenord igen.", "El inicio de sesión tardó demasiado. Introduce de nuevo tu nombre de usuario y tu contraseña."]),
    ("err.scope_widen", ["You can only hand over groups you hold yourself.", "Sie können nur Gruppen weitergeben, die Sie selbst haben.", "Vous ne pouvez confier que des groupes que vous avez vous-même.", "Możesz przekazać tylko te grupy, które masz.", "Voit luovuttaa vain ryhmiä, jotka sinulla itselläsi on.", "Du kan bara lämna över grupper som du själv har.", "Solo puedes ceder los grupos que tienes."]),
    ("err.no_scope", ["Choose at least one group, or deny.", "Wählen Sie mindestens eine Gruppe oder lehnen Sie ab.", "Choisissez au moins un groupe, ou refusez.", "Wybierz co najmniej jedną grupę albo odmów.", "Valitse vähintään yksi ryhmä tai kiellä pääsy.", "Välj minst en grupp, eller neka.", "Elige al menos un grupo o deniega el acceso."]),
    ("err.mobile_admin", ["A mobile app is never given administrative groups. Untick them.", "Eine mobile App erhält nie administrative Gruppen. Entfernen Sie diese Haken.", "Une application mobile ne reçoit jamais de groupes d’administration. Décochez-les.", "Aplikacja mobilna nigdy nie otrzymuje grup administracyjnych. Odznacz je.", "Mobiilisovellukselle ei koskaan anneta hallinnollisia ryhmiä. Poista niiden valinta.", "En mobilapp får aldrig administrativa grupper. Avmarkera dem.", "Una aplicación móvil nunca recibe grupos de administración. Desmárcalos."]),
    ("err.mobile_scope", ["A mobile app can only be given the groups it declared and that you hold.", "Eine mobile App kann nur Gruppen erhalten, die sie angegeben hat und die Sie selbst haben.", "Une application mobile ne peut recevoir que les groupes qu’elle a déclarés et que vous avez vous-même.", "Aplikacji mobilnej można przekazać tylko te z Twoich grup, które zadeklarowała.", "Mobiilisovellukselle voi antaa vain ryhmiä, jotka se on ilmoittanut ja jotka sinulla on.", "En mobilapp kan bara få de grupper som den har angett och som du har.", "A una aplicación móvil solo se le pueden dar los grupos que declaró y que tú tienes."]),
    ("err.devices_full", ["You already have the most devices signed in that this instance allows. End one under Customize, Security, Devices, then try again.", "Sie haben bereits so viele Geräte angemeldet, wie diese Instanz erlaubt. Widerrufen Sie eines unter „Anpassen“, „Sicherheit“, „Geräte“ und versuchen Sie es erneut.", "Vous avez déjà atteint le nombre maximal d’appareils connectés que cette instance autorise. Révoquez-en un sous Personnaliser, Sécurité, Appareils, puis réessayez.", "Masz już tyle zalogowanych urządzeń, na ile pozwala ta instancja. Wyloguj jedno z nich (Dostosowanie, Bezpieczeństwo, Urządzenia) i spróbuj ponownie.", "Sinulla on jo niin monta kirjautunutta laitetta kuin tämä instanssi sallii. Mitätöi jokin niistä kohdassa Mukauta, Tietoturva, Laitteet ja yritä uudelleen.", "Du har redan så många inloggade enheter som den här instansen tillåter. Logga ut en av dem under Anpassa, Säkerhet, Enheter och försök igen.", "Ya tienes el máximo de dispositivos con sesión iniciada que permite esta instancia. Cierra la sesión de uno en Personalizar, Seguridad, Dispositivos y vuelve a intentarlo."]),
    ("err.expiry", ["Choose how long the access lasts.", "Wählen Sie, wie lange der Zugriff gilt.", "Choisissez la durée de l’accès.", "Wybierz, jak długo ma trwać dostęp.", "Valitse, kuinka kauan pääsy on voimassa.", "Välj hur länge åtkomsten ska gälla.", "Elige cuánto dura el acceso."]),
    ("consent.cap", ["This account signs in with Microsoft only, so access can last {days} days at most.", "Dieses Konto meldet sich nur mit Microsoft an, deshalb gilt der Zugriff höchstens {days} Tage.", "Ce compte se connecte uniquement avec Microsoft ; l’accès peut donc durer {days} jours au maximum.", "To konto loguje się wyłącznie przez Microsoft, dlatego dostęp może trwać najwyżej {days} dni.", "Tällä tilillä kirjaudutaan vain Microsoftilla, joten pääsy voi olla voimassa enintään {days} päivää.", "Det här kontot loggar bara in med Microsoft, så åtkomsten kan gälla i högst {days} dagar.", "Esta cuenta inicia sesión solo con Microsoft, por lo que el acceso puede durar como máximo {days} días."]),
    ("err.expiry_cap", ["That period is longer than this account may give. Choose a shorter one.", "Dieser Zeitraum ist länger, als dieses Konto erlauben darf. Wählen Sie einen kürzeren.", "Cette durée dépasse ce que ce compte peut accorder. Choisissez-en une plus courte.", "Ten okres jest dłuższy, niż dopuszcza to konto. Wybierz krótszy.", "Aika on pidempi kuin tälle tilille sallitaan. Valitse lyhyempi.", "Den perioden är längre än vad det här kontot får ge. Välj en kortare.", "Ese periodo es más largo de lo que puede conceder esta cuenta. Elige uno más corto."]),
    ("ms.button", ["Sign in with Microsoft", "Mit Microsoft anmelden", "Se connecter avec Microsoft", "Zaloguj się przez Microsoft", "Kirjaudu Microsoftilla", "Logga in med Microsoft", "Iniciar sesión con Microsoft"]),
    ("ms.note", ["You are taken to Microsoft to sign in and then come back to this page.", "Sie werden zur Anmeldung zu Microsoft weitergeleitet und kehren danach auf diese Seite zurück.", "La connexion se fait chez Microsoft, puis vous revenez sur cette page.", "Przejdziesz do Microsoft, aby się zalogować, a potem wrócisz na tę stronę.", "Siirryt Microsoftin sivulle kirjautumaan ja palaat sitten tälle sivulle.", "Du skickas till Microsoft för att logga in och kommer sedan tillbaka till den här sidan.", "Irás a Microsoft para iniciar sesión y después volverás a esta página."]),
    ("err.ms_cancelled", ["The sign-in with Microsoft was cancelled. Try again.", "Die Anmeldung bei Microsoft wurde abgebrochen. Versuchen Sie es erneut.", "La connexion avec Microsoft a été annulée. Réessayez.", "Logowanie przez Microsoft zostało anulowane. Spróbuj ponownie.", "Kirjautuminen Microsoftilla peruutettiin. Yritä uudelleen.", "Inloggningen med Microsoft avbröts. Försök igen.", "Se canceló el inicio de sesión con Microsoft. Inténtalo de nuevo."]),
    ("err.ms_unavailable", ["The sign-in with Microsoft is not available right now. Try again in a few minutes.", "Die Anmeldung bei Microsoft ist gerade nicht möglich. Versuchen Sie es in einigen Minuten erneut.", "La connexion avec Microsoft n’est pas disponible pour le moment. Réessayez dans quelques minutes.", "Logowanie przez Microsoft jest teraz niedostępne. Spróbuj ponownie za kilka minut.", "Kirjautuminen Microsoftilla ei ole juuri nyt käytettävissä. Yritä uudelleen muutaman minuutin kuluttua.", "Inloggningen med Microsoft är inte tillgänglig just nu. Försök igen om några minuter.", "El inicio de sesión con Microsoft no está disponible en este momento. Inténtalo de nuevo en unos minutos."]),
    ("err.ms_busy", ["Too many sign-ins with Microsoft at once. Wait a minute and try again.", "Zu viele Anmeldungen bei Microsoft gleichzeitig. Warten Sie eine Minute und versuchen Sie es erneut.", "Trop de connexions avec Microsoft en même temps. Attendez une minute et réessayez.", "Zbyt wiele jednoczesnych logowań przez Microsoft. Poczekaj minutę i spróbuj ponownie.", "Liian monta kirjautumista Microsoftilla yhtä aikaa. Odota minuutti ja yritä uudelleen.", "För många inloggningar med Microsoft samtidigt. Vänta en minut och försök igen.", "Demasiados inicios de sesión con Microsoft a la vez. Espera un minuto e inténtalo de nuevo."]),
    ("err.ms_failed", ["The sign-in with Microsoft did not work. Try again. If it keeps failing, ask your administrator.", "Die Anmeldung bei Microsoft hat nicht funktioniert. Versuchen Sie es erneut. Wenn es weiterhin nicht funktioniert, fragen Sie Ihren Administrator.", "La connexion avec Microsoft n’a pas fonctionné. Réessayez. Si le problème persiste, adressez-vous à votre administrateur.", "Logowanie przez Microsoft nie powiodło się. Spróbuj ponownie. Jeśli problem się powtarza, skontaktuj się z administratorem.", "Kirjautuminen Microsoftilla ei onnistunut. Yritä uudelleen. Jos se ei vieläkään onnistu, ota yhteyttä ylläpitäjään.", "Inloggningen med Microsoft fungerade inte. Försök igen. Om det fortsätter att misslyckas, fråga din administratör.", "El inicio de sesión con Microsoft no funcionó. Inténtalo de nuevo. Si sigue fallando, consulta a tu administrador."]),
    ("login.title", ["Sign in to continue", "Anmelden, um fortzufahren", "Connectez-vous pour continuer", "Zaloguj się, aby kontynuować", "Kirjaudu jatkaaksesi", "Logga in för att fortsätta", "Inicia sesión para continuar"]),
    ("login.lead", ["{app} wants to connect to this obop instance. Sign in with your obop account to decide what it may do.", "{app} möchte sich mit dieser obop-Instanz verbinden. Melden Sie sich mit Ihrem obop-Konto an, um zu entscheiden, was die Anwendung darf.", "L’application {app} souhaite se connecter à cette instance obop. Connectez-vous avec votre compte obop pour décider de ce que l’application peut faire.", "{app} chce połączyć się z tą instancją obop. Zaloguj się na swoje konto obop, aby zdecydować, co aplikacja może robić.", "{app} haluaa muodostaa yhteyden tähän obop-instanssiin. Kirjaudu obop-tililläsi ja päätä, mitä se saa tehdä.", "{app} vill ansluta till den här obop-instansen. Logga in med ditt obop-konto för att bestämma vad den får göra.", "{app} quiere conectarse a esta instancia de obop. Inicia sesión con tu cuenta de obop para decidir qué puede hacer."]),
    ("login.user", ["Username", "Benutzername", "Nom d’utilisateur", "Nazwa użytkownika", "Käyttäjätunnus", "Användarnamn", "Nombre de usuario"]),
    ("login.password", ["Password", "Passwort", "Mot de passe", "Hasło", "Salasana", "Lösenord", "Contraseña"]),
    ("login.submit", ["Sign in", "Anmelden", "Se connecter", "Zaloguj się", "Kirjaudu", "Logga in", "Iniciar sesión"]),
    ("mfa.title", ["Two-factor code", "Zwei-Faktor-Code", "Code d’authentification à deux facteurs", "Kod weryfikacyjny", "Kaksivaiheisen tunnistautumisen koodi", "Tvåfaktorskod", "Código de autenticación en dos pasos"]),
    ("mfa.lead", ["Enter the 6-digit code from your authenticator app, or one of your recovery codes.", "Geben Sie den 6-stelligen Code aus Ihrer Authenticator-App oder einen Ihrer Wiederherstellungscodes ein.", "Saisissez le code à 6 chiffres de votre application d’authentification, ou l’un de vos codes de récupération.", "Wpisz 6-cyfrowy kod z aplikacji uwierzytelniającej lub jeden z kodów odzyskiwania.", "Anna todennussovelluksen 6-numeroinen koodi tai jokin palautuskoodeistasi.", "Ange den sexsiffriga koden från din autentiseringsapp eller en av dina återställningskoder.", "Introduce el código de 6 dígitos de tu aplicación de autenticación o uno de tus códigos de recuperación."]),
    ("mfa.code", ["Code", "Code", "Code", "Kod", "Koodi", "Kod", "Código"]),
    ("mfa.submit", ["Verify", "Bestätigen", "Vérifier", "Zweryfikuj", "Vahvista", "Verifiera", "Verificar"]),
    ("pk.or", ["or", "oder", "ou", "lub", "tai", "eller", "o"]),
    ("login.passkey", ["Sign in with a passkey", "Mit einem Passkey anmelden", "Se connecter avec une clé d’accès", "Zaloguj się kluczem dostępu", "Kirjaudu pääsyavaimella", "Logga in med en passkey", "Iniciar sesión con una clave de acceso"]),
    ("mfa.passkey", ["Use a passkey instead", "Stattdessen einen Passkey verwenden", "Utiliser plutôt une clé d’accès", "Użyj klucza dostępu", "Käytä sen sijaan pääsyavainta", "Använd en passkey i stället", "Usar una clave de acceso"]),
    ("err.passkey", ["That passkey could not be used to sign in. It may not be set up for signing in without a password. Use your password instead.", "Dieser Passkey konnte nicht zur Anmeldung verwendet werden. Möglicherweise ist er nicht für die Anmeldung ohne Passwort eingerichtet. Verwenden Sie stattdessen Ihr Passwort.", "Cette clé d’accès n’a pas pu servir à se connecter. Elle n’est peut-être pas configurée pour la connexion sans mot de passe. Utilisez plutôt votre mot de passe.", "Tym kluczem dostępu nie można się zalogować. Być może nie jest skonfigurowany do logowania bez hasła. Zaloguj się hasłem.", "Tällä pääsyavaimella ei voitu kirjautua. Sitä ei ehkä ole sallittu kirjautumiseen ilman salasanaa. Kirjaudu salasanalla.", "Din passkey kunde inte användas för att logga in. Den kanske inte är inställd för inloggning utan lösenord. Använd lösenordet i stället.", "No se pudo usar esa clave de acceso para iniciar sesión. Quizá no esté configurada para entrar sin contraseña. Usa tu contraseña."]),
    ("err.passkey_browser", ["The passkey was not accepted, or the request was cancelled. Try again, or use your password.", "Der Passkey wurde nicht akzeptiert, oder die Anfrage wurde abgebrochen. Versuchen Sie es erneut oder verwenden Sie Ihr Passwort.", "La clé d’accès n’a pas été acceptée, ou la demande a été annulée. Réessayez, ou utilisez votre mot de passe.", "Klucz dostępu nie został przyjęty albo żądanie anulowano. Spróbuj ponownie lub użyj hasła.", "Pääsyavainta ei hyväksytty, tai pyyntö peruutettiin. Yritä uudelleen tai käytä salasanaa.", "Din passkey godtogs inte, eller så avbröts begäran. Försök igen eller använd lösenordet.", "No se aceptó la clave de acceso o se canceló la solicitud. Inténtalo de nuevo o usa tu contraseña."]),
    ("consent.title", ["Connect {app}?", "{app} verbinden?", "Connecter {app} ?", "Połączyć {app}?", "Yhdistetäänkö {app}?", "Ansluta {app}?", "¿Conectar {app}?"]),
    ("consent.signed_in", ["Signed in as {user}.", "Angemeldet als {user}.", "Connecté en tant que {user}.", "Zalogowano jako {user}.", "Kirjautunut käyttäjänä {user}.", "Inloggad som {user}.", "Sesión iniciada como {user}."]),
    ("consent.switch", ["Not you? Use another account", "Nicht Sie? Anderes Konto verwenden", "Ce n’est pas vous ? Utiliser un autre compte", "To nie Ty? Użyj innego konta", "Etkö ole tämä käyttäjä? Käytä toista tiliä", "Inte du? Använd ett annat konto", "¿No eres tú? Usar otra cuenta"]),
    ("consent.who", ["Who is asking", "Wer anfragt", "Qui fait la demande", "Kto o to prosi", "Kuka pyytää", "Vem som frågar", "Quién lo solicita"]),
    ("consent.who_body", ["{app} registered itself with this instance. obop cannot verify who runs it. After you answer, your browser goes to {host}. Only continue if you started this connection yourself.", "{app} hat sich selbst bei dieser Instanz registriert. obop kann nicht prüfen, wer die Anwendung betreibt. Nach Ihrer Antwort wechselt Ihr Browser zu {host}. Fahren Sie nur fort, wenn Sie diese Verbindung selbst gestartet haben.", "L’application {app} s’est enregistrée elle-même auprès de cette instance. obop ne peut pas vérifier qui l’exploite. Après votre réponse, votre navigateur ira vers {host}. Ne continuez que si vous avez lancé cette connexion vous-même.", "Aplikacja {app} sama zarejestrowała się w tej instancji. obop nie może sprawdzić, kto ją prowadzi. Po Twojej odpowiedzi przeglądarka przejdzie do {host}. Kontynuuj tylko wtedy, gdy to Ty rozpoczynasz to połączenie.", "{app} on rekisteröitynyt itse tähän instanssiin. obop ei voi tarkistaa, kuka sitä ylläpitää. Vastauksesi jälkeen selaimesi siirtyy osoitteeseen {host}. Jatka vain, jos aloitit tämän yhdistämisen itse.", "{app} har registrerat sig själv hos den här instansen. obop kan inte kontrollera vem som står bakom appen. När du har svarat går webbläsaren till {host}. Fortsätt bara om du själv startade anslutningen.", "{app} se registró por sí misma en esta instancia. obop no puede comprobar quién la gestiona. Cuando respondas, el navegador irá a {host}. Continúa solo si fuiste tú quien inició esta conexión."]),
    ("consent.groups", ["What it may do: permission groups to hand over", "Was die Anwendung darf: Berechtigungsgruppen, die Sie weitergeben", "Ce qu’elle peut faire : groupes de droits à lui confier", "Co może robić: grupy uprawnień do przekazania", "Mitä se saa tehdä: luovutettavat käyttöoikeusryhmät", "Vad den får göra: behörighetsgrupper att lämna över", "Qué puede hacer: grupos de permisos que le cedes"]),
    ("consent.groups_help", ["The application acts as you, with only the groups you tick. It can never do more than you can.", "Die Anwendung handelt in Ihrem Namen, nur mit den angekreuzten Gruppen. Sie kann nie mehr als Sie selbst.", "L’application agit en votre nom, avec seulement les groupes que vous cochez. Elle ne peut jamais faire plus que vous.", "Aplikacja działa w Twoim imieniu i ma tylko zaznaczone grupy. Nigdy nie może zrobić więcej niż Ty.", "Sovellus toimii nimissäsi, ja sillä on vain valitsemasi ryhmät. Se ei voi koskaan tehdä enempää kuin sinä.", "Appen agerar som du, bara med de grupper du kryssar i. Den kan aldrig göra mer än du.", "La aplicación actúa en tu nombre, solo con los grupos que marques. Nunca puede hacer más que tú."]),
    ("consent.admin_tag", ["administrative", "administrativ", "administration", "administracyjna", "hallinnollinen", "administrativ", "de administración"]),
    ("consent.no_groups", ["Your account holds no permission groups, so there is nothing to hand over.", "Ihr Konto hat keine Berechtigungsgruppen, es gibt also nichts weiterzugeben.", "Votre compte n’a aucun groupe de droits : il n’y a rien à confier.", "Twoje konto nie ma żadnych grup uprawnień, więc nie ma czego przekazać.", "Tililläsi ei ole käyttöoikeusryhmiä, joten luovutettavaa ei ole.", "Ditt konto har inga behörighetsgrupper, så det finns inget att lämna över.", "Tu cuenta no tiene grupos de permisos, así que no hay nada que ceder."]),
    ("consent.expiry", ["Access ends after", "Der Zugriff endet nach", "L’accès prend fin après", "Dostęp wygasa po", "Pääsyn kesto", "Åtkomsten upphör efter", "El acceso termina al cabo de"]),
    ("consent.d1", ["1 day", "1 Tag", "1 jour", "1 dniu", "1 päivä", "1 dag", "1 día"]),
    ("consent.d7", ["7 days", "7 Tagen", "7 jours", "7 dniach", "7 päivää", "7 dagar", "7 días"]),
    ("consent.d30", ["30 days", "30 Tagen", "30 jours", "30 dniach", "30 päivää", "30 dagar", "30 días"]),
    ("consent.d90", ["90 days", "90 Tagen", "90 jours", "90 dniach", "90 päivää", "90 dagar", "90 días"]),
    ("consent.facts", ["Good to know", "Gut zu wissen", "Bon à savoir", "Warto wiedzieć", "Hyvä tietää", "Bra att veta", "Conviene saber"]),
    ("consent.f1", ["What the application does is recorded as an action of your agent, under your name.", "Was die Anwendung tut, wird als Aktion Ihres Agenten unter Ihrem Namen aufgezeichnet.", "Ce que fait l’application est enregistré comme une action de votre agent, sous votre nom.", "To, co robi aplikacja, jest zapisywane jako działanie Twojego agenta, pod Twoim nazwiskiem.", "Sovelluksen toimet tallennetaan agenttisi toimina sinun nimissäsi.", "Det appen gör registreras som en åtgärd av din agent, i ditt namn.", "Lo que hace la aplicación se registra como una acción de tu agente, a tu nombre."]),
    ("consent.f2", ["Steps that need approval still wait for a person to approve them in obop. The application cannot approve its own proposals.", "Schritte, die eine Genehmigung brauchen, warten weiterhin auf eine Person, die sie in obop genehmigt. Die Anwendung kann ihre eigenen Vorschläge nicht genehmigen.", "Les étapes soumises à approbation attendent toujours qu’une personne les approuve dans obop. L’application ne peut pas approuver ses propres propositions.", "Kroki wymagające zatwierdzenia nadal czekają, aż człowiek zatwierdzi je w obop. Aplikacja nie może zatwierdzać własnych propozycji.", "Hyväksyntää vaativat vaiheet odottavat edelleen, että ihminen hyväksyy ne obopissa. Sovellus ei voi hyväksyä omia ehdotuksiaan.", "Steg som kräver godkännande väntar fortfarande på att en person godkänner dem i obop. Appen kan inte godkänna sina egna förslag.", "Los pasos que requieren aprobación siguen esperando a que una persona los apruebe en obop. La aplicación no puede aprobar sus propias propuestas."]),
    ("consent.f3", ["You can end this at any time under Customize, Security, Connected apps.", "Sie können das jederzeit unter „Anpassen“, „Sicherheit“, „Verbundene Apps“ beenden.", "Vous pouvez y mettre fin à tout moment sous Personnaliser, Sécurité, Applications connectées.", "Dostęp możesz odebrać w każdej chwili: Dostosowanie, Bezpieczeństwo, Połączone aplikacje.", "Voit lopettaa tämän milloin tahansa kohdassa Mukauta, Tietoturva, Yhdistetyt sovellukset.", "Du kan avsluta detta när som helst under Anpassa, Säkerhet, Anslutna appar.", "Puedes poner fin a este acceso en cualquier momento en Personalizar, Seguridad, Aplicaciones conectadas."]),
    ("consent.who_body_mobile", ["{app} is a mobile app that registered itself with this instance. obop cannot verify who made it. After you answer, your phone hands the result to the app on this phone that registered the scheme {host}; if another app registered the same scheme, it could receive it. Only continue if you started this sign-in yourself, on your own phone.", "{app} ist eine mobile App, die sich selbst bei dieser Instanz registriert hat. obop kann nicht prüfen, wer sie erstellt hat. Nach Ihrer Antwort übergibt Ihr Telefon das Ergebnis an die App auf diesem Telefon, die das Schema {host} registriert hat; hat eine andere App dasselbe Schema registriert, könnte sie es erhalten. Fahren Sie nur fort, wenn Sie diese Anmeldung selbst auf Ihrem eigenen Telefon gestartet haben.", "{app} est une application mobile qui s’est enregistrée elle-même auprès de cette instance. obop ne peut pas vérifier qui l’a créée. Après votre réponse, votre téléphone transmet le résultat à l’application de ce téléphone qui a enregistré le schéma {host} ; si une autre application a enregistré le même schéma, elle pourrait le recevoir. Ne continuez que si vous avez lancé cette connexion vous-même, sur votre propre téléphone.", "{app} to aplikacja mobilna, która sama zarejestrowała się w tej instancji. obop nie może sprawdzić, kto ją stworzył. Po Twojej odpowiedzi telefon przekaże wynik do aplikacji, która na tym telefonie zarejestrowała schemat {host}; jeśli ten sam schemat zarejestrowała inna aplikacja, wynik może trafić do niej. Kontynuuj tylko wtedy, gdy to Ty rozpoczynasz to logowanie na własnym telefonie.", "{app} on mobiilisovellus, joka on rekisteröitynyt itse tähän instanssiin. obop ei voi tarkistaa, kuka sen on tehnyt. Vastauksesi jälkeen puhelimesi antaa tuloksen tämän puhelimen sovellukselle, joka on rekisteröinyt skeeman {host}; jos toinen sovellus on rekisteröinyt saman skeeman, se voi saada tuloksen. Jatka vain, jos aloitit tämän kirjautumisen itse omalla puhelimellasi.", "{app} är en mobilapp som har registrerat sig själv hos den här instansen. obop kan inte kontrollera vem som har gjort den. När du har svarat lämnar telefonen över resultatet till appen på den här telefonen som har registrerat URL-schemat {host}; om en annan app har registrerat samma URL-schema kan den få det. Fortsätt bara om du själv startade den här inloggningen, på din egen telefon.", "{app} es una aplicación móvil que se registró por sí misma en esta instancia. obop no puede comprobar quién la creó. Cuando respondas, tu teléfono entregará el resultado a la aplicación de este teléfono que registró el esquema {host}; si otra aplicación registró el mismo esquema, podría recibirlo. Continúa solo si fuiste tú quien empezó este inicio de sesión, en tu propio teléfono."]),
    ("consent.f1_mobile", ["What the app does is recorded under your name, the same as what you do yourself. The record does not say which device it came from.", "Was die App tut, wird unter Ihrem Namen aufgezeichnet, genauso wie das, was Sie selbst tun. Aus der Aufzeichnung geht nicht hervor, von welchem Gerät es kam.", "Ce que fait l’application est enregistré sous votre nom, comme ce que vous faites vous-même. Rien n’y indique de quel appareil cela vient.", "To, co robi aplikacja, jest zapisywane pod Twoim nazwiskiem, tak samo jak Twoje własne działania. Zapis nie wskazuje, z którego urządzenia pochodzi.", "Sovelluksen toimet tallennetaan sinun nimissäsi, samoin kuin omat toimesi. Merkinnästä ei näy, miltä laitteelta ne tulivat.", "Det appen gör registreras i ditt namn, på samma sätt som det du gör själv. Registreringen visar inte vilken enhet det kom från.", "Lo que hace la aplicación se registra a tu nombre, igual que lo que haces tú. El registro no dice de qué dispositivo procede."]),
    ("consent.f2_mobile", ["The app acts as you with only the groups you tick, and steps that need approval do not wait for another person when it does them. It never manages your password, second factor, passkeys or other apps, it can only see and sign out its own device, and it is never given an administrative or approving group.", "Die App handelt in Ihrem Namen, nur mit den angekreuzten Gruppen, und Schritte, die eine Genehmigung brauchen, warten bei ihr nicht auf eine andere Person. Sie verwaltet nie Ihr Passwort, Ihren zweiten Faktor, Ihre Passkeys oder andere Apps, sie sieht nur ihr eigenes Gerät und kann nur dieses abmelden, und sie erhält nie eine Gruppe mit Administrator- oder Genehmigungsrechten.", "L’application agit en votre nom, avec seulement les groupes que vous cochez, et les étapes soumises à approbation n’attendent pas une autre personne quand c’est elle qui les exécute. Elle ne gère jamais votre mot de passe, votre second facteur, vos clés d’accès ni d’autres applications, elle ne peut voir et déconnecter que son propre appareil, et elle ne reçoit jamais de groupe d’administration ou d’approbation.", "Aplikacja działa w Twoim imieniu i ma tylko zaznaczone grupy, a kroki wymagające zatwierdzenia, które wykonuje, nie czekają na inną osobę. Aplikacja nigdy nie zarządza Twoim hasłem, drugim składnikiem, kluczami dostępu ani innymi aplikacjami, widzi i może wylogować tylko własne urządzenie i nigdy nie otrzymuje grupy administracyjnej ani zatwierdzającej.", "Sovellus toimii nimissäsi, ja sillä on vain valitsemasi ryhmät. Hyväksyntää vaativat vaiheet eivät odota toista ihmistä, kun sovellus tekee ne. Se ei koskaan hallitse salasanaasi, toista tunnistautumisvaihettasi, pääsyavaimiasi eikä muita sovelluksia, se näkee ja voi kirjata ulos vain oman laitteensa, eikä sille koskaan anneta hallinnollista tai hyväksyvää ryhmää.", "Appen agerar som du, bara med de grupper du kryssar i, och steg som kräver godkännande väntar inte på någon annan person när den gör dem. Den hanterar aldrig ditt lösenord, ditt andra steg, dina passkeys eller andra appar, den kan bara se och logga ut sin egen enhet och den får aldrig en grupp som ger rätt att administrera eller godkänna.", "La aplicación actúa en tu nombre, solo con los grupos que marques, y los pasos que requieren aprobación no esperan a otra persona cuando los hace ella. Nunca gestiona tu contraseña, tu segundo factor, tus claves de acceso ni otras aplicaciones, solo puede ver su propio dispositivo y cerrar la sesión en él, y nunca recibe un grupo de administración ni de aprobación."]),
    ("consent.f3_mobile", ["You can end this at any time under Customize, Security, Devices.", "Sie können das jederzeit unter „Anpassen“, „Sicherheit“, „Geräte“ beenden.", "Vous pouvez y mettre fin à tout moment sous Personnaliser, Sécurité, Appareils.", "Dostęp możesz odebrać w każdej chwili: Dostosowanie, Bezpieczeństwo, Urządzenia.", "Voit lopettaa tämän milloin tahansa kohdassa Mukauta, Tietoturva, Laitteet.", "Du kan avsluta detta när som helst under Anpassa, Säkerhet, Enheter.", "Puedes poner fin a este acceso en cualquier momento en Personalizar, Seguridad, Dispositivos."]),
    ("consent.who_body_mobile_loopback", ["{app} says it is a mobile app that registered itself with this instance. It asks for the result to be sent to {host}, which is a program running on this computer, not an app on a phone. obop cannot verify who made it. Only continue if you started this sign-in yourself, on this computer.", "{app} bezeichnet sich als mobile App und hat sich selbst bei dieser Instanz registriert. Das Ergebnis soll an {host} gesendet werden, ein Programm auf diesem Computer, keine App auf einem Telefon. obop kann nicht prüfen, wer sie erstellt hat. Fahren Sie nur fort, wenn Sie diese Anmeldung selbst auf diesem Computer gestartet haben.", "{app} se présente comme une application mobile qui s’est enregistrée elle-même auprès de cette instance. Elle demande que le résultat soit envoyé à {host}, un programme qui s’exécute sur cet ordinateur et non une application sur un téléphone. obop ne peut pas vérifier qui l’a créée. Ne continuez que si vous avez lancé cette connexion vous-même, sur cet ordinateur.", "{app} przedstawia się jako aplikacja mobilna, która sama zarejestrowała się w tej instancji. Prosi o wysłanie wyniku na adres {host}, czyli do programu działającego na tym komputerze, a nie do aplikacji na telefonie. obop nie może sprawdzić, kto ją stworzył. Kontynuuj tylko wtedy, gdy to Ty rozpoczynasz to logowanie na tym komputerze.", "{app} ilmoittaa olevansa mobiilisovellus, joka on rekisteröitynyt itse tähän instanssiin. Se pyytää lähettämään tuloksen osoitteeseen {host}, eli tällä tietokoneella toimivalle ohjelmalle, ei puhelimen sovellukselle. obop ei voi tarkistaa, kuka sen on tehnyt. Jatka vain, jos aloitit tämän kirjautumisen itse tällä tietokoneella.", "{app} uppger sig vara en mobilapp som har registrerat sig själv hos den här instansen. Den ber om att resultatet skickas till {host}, som är ett program på den här datorn och inte en app på en telefon. obop kan inte kontrollera vem som har gjort den. Fortsätt bara om du själv startade den här inloggningen, på den här datorn.", "{app} dice ser una aplicación móvil que se registró por sí misma en esta instancia. Pide que el resultado se envíe a {host}, que es un programa que se ejecuta en este ordenador, no una aplicación de un teléfono. obop no puede comprobar quién la creó. Continúa solo si fuiste tú quien empezó este inicio de sesión, en este ordenador."]),
    ("consent.mobile_none", ["This app asked for no permission groups that you hold, so it gets none. It can sign in and sign itself out, and nothing else.", "Diese App hat keine Berechtigungsgruppen angefordert, die Sie haben, deshalb erhält sie keine. Sie kann sich nur anmelden und wieder abmelden, sonst nichts.", "Cette application n’a demandé aucun groupe de droits que vous avez vous-même : elle n’en reçoit donc aucun. Elle peut se connecter et se déconnecter, rien d’autre.", "Ta aplikacja nie poprosiła o żadną z Twoich grup uprawnień, więc żadnej nie otrzymuje. Może się zalogować i wylogować, nic więcej.", "Tämä sovellus ei pyytänyt yhtään sellaista käyttöoikeusryhmää, joka sinulla on, joten se ei saa ryhmiä. Se voi vain kirjautua sisään ja kirjata itsensä ulos.", "Den här appen bad inte om några behörighetsgrupper som du har, så den får inga. Den kan logga in och logga ut sig själv, inget mer.", "Esta aplicación no pidió ningún grupo de permisos que tengas, así que no recibe ninguno. Puede iniciar y cerrar su propia sesión, y nada más."]),
    ("consent.allow", ["Allow", "Erlauben", "Autoriser", "Zezwól", "Salli", "Tillåt", "Permitir"]),
    ("consent.deny", ["Deny", "Ablehnen", "Refuser", "Odmów", "Kiellä", "Neka", "Denegar"]),
    // ---- Instance branding (docs/spec/branding.md, sections 7 and 10) -------------------------
    // The neutral twins of the five texts above that name the product, shown in every language
    // whenever a brand is set (`TWINS`), and the one fixed sentence for a client that is named like
    // the instance. A twin has the placeholders of its base text, none names a product (a test of
    // `obop-http` scans them), and the three "who" twins name the application twice, as `{app}`,
    // in the claim sentence too: a pronoun could be read as the instance.
    // The English drafts are the spec's. The six translations of each of the six keys (36 cells)
    // are MACHINE-DRAFTED, written from the existing translations of the base texts, and nobody who
    // speaks the language has read them. They are flagged in docs/ISSUES.md BRN1 and in spec
    // section 7 (Q71 item 2): the owner and counsel confirm them before a real customer's people
    // see them. They show only on an instance that has set a brand.
    ("login.lead.neutral", ["{app} wants to connect to this instance. Sign in with your account to decide what it may do.", "{app} möchte sich mit dieser Instanz verbinden. Melden Sie sich mit Ihrem Konto an, um zu entscheiden, was die Anwendung darf.", "L’application {app} souhaite se connecter à cette instance. Connectez-vous avec votre compte pour décider de ce que l’application peut faire.", "{app} chce połączyć się z tą instancją. Zaloguj się na swoje konto, aby zdecydować, co aplikacja może robić.", "{app} haluaa muodostaa yhteyden tähän instanssiin. Kirjaudu tililläsi ja päätä, mitä se saa tehdä.", "{app} vill ansluta till den här instansen. Logga in med ditt konto för att bestämma vad den får göra.", "{app} quiere conectarse a esta instancia. Inicia sesión con tu cuenta para decidir qué puede hacer."]),
    ("consent.who_body.neutral", ["{app} registered itself with this instance. This instance cannot verify who runs {app}. After you answer, your browser goes to {host}. Only continue if you started this connection yourself.", "{app} hat sich selbst bei dieser Instanz registriert. Diese Instanz kann nicht prüfen, wer {app} betreibt. Nach Ihrer Antwort wechselt Ihr Browser zu {host}. Fahren Sie nur fort, wenn Sie diese Verbindung selbst gestartet haben.", "L’application {app} s’est enregistrée elle-même auprès de cette instance. Cette instance ne peut pas vérifier qui exploite {app}. Après votre réponse, votre navigateur ira vers {host}. Ne continuez que si vous avez lancé cette connexion vous-même.", "Aplikacja {app} sama zarejestrowała się w tej instancji. Ta instancja nie może sprawdzić, kto prowadzi aplikację {app}. Po Twojej odpowiedzi przeglądarka przejdzie do {host}. Kontynuuj tylko wtedy, gdy to Ty rozpoczynasz to połączenie.", "{app} on rekisteröitynyt itse tähän instanssiin. Tämä instanssi ei voi tarkistaa, kuka ylläpitää sovellusta {app}. Vastauksesi jälkeen selaimesi siirtyy osoitteeseen {host}. Jatka vain, jos aloitit tämän yhdistämisen itse.", "{app} har registrerat sig själv hos den här instansen. Den här instansen kan inte kontrollera vem som står bakom {app}. När du har svarat går webbläsaren till {host}. Fortsätt bara om du själv startade anslutningen.", "{app} se registró por sí misma en esta instancia. Esta instancia no puede comprobar quién gestiona {app}. Cuando respondas, el navegador irá a {host}. Continúa solo si fuiste tú quien inició esta conexión."]),
    ("consent.f2.neutral", ["Steps that need approval still wait for a person to approve them in the back office. The application cannot approve its own proposals.", "Schritte, die eine Genehmigung brauchen, warten weiterhin auf eine Person, die sie im Backoffice genehmigt. Die Anwendung kann ihre eigenen Vorschläge nicht genehmigen.", "Les étapes soumises à approbation attendent toujours qu’une personne les approuve dans le back-office. L’application ne peut pas approuver ses propres propositions.", "Kroki wymagające zatwierdzenia nadal czekają, aż człowiek zatwierdzi je w panelu. Aplikacja nie może zatwierdzać własnych propozycji.", "Hyväksyntää vaativat vaiheet odottavat edelleen, että ihminen hyväksyy ne hallinnassa. Sovellus ei voi hyväksyä omia ehdotuksiaan.", "Steg som kräver godkännande väntar fortfarande på att en person godkänner dem i back office. Appen kan inte godkänna sina egna förslag.", "Los pasos que requieren aprobación siguen esperando a que una persona los apruebe en el back office. La aplicación no puede aprobar sus propias propuestas."]),
    ("consent.who_body_mobile.neutral", ["{app} is a mobile app that registered itself with this instance. This instance cannot verify who made {app}. After you answer, your phone hands the result to the app on this phone that registered the scheme {host}; if another app registered the same scheme, it could receive it. Only continue if you started this sign-in yourself, on your own phone.", "{app} ist eine mobile App, die sich selbst bei dieser Instanz registriert hat. Diese Instanz kann nicht prüfen, wer {app} erstellt hat. Nach Ihrer Antwort übergibt Ihr Telefon das Ergebnis an die App auf diesem Telefon, die das Schema {host} registriert hat; hat eine andere App dasselbe Schema registriert, könnte sie es erhalten. Fahren Sie nur fort, wenn Sie diese Anmeldung selbst auf Ihrem eigenen Telefon gestartet haben.", "{app} est une application mobile qui s’est enregistrée elle-même auprès de cette instance. Cette instance ne peut pas vérifier qui a créé {app}. Après votre réponse, votre téléphone transmet le résultat à l’application de ce téléphone qui a enregistré le schéma {host} ; si une autre application a enregistré le même schéma, elle pourrait le recevoir. Ne continuez que si vous avez lancé cette connexion vous-même, sur votre propre téléphone.", "{app} to aplikacja mobilna, która sama zarejestrowała się w tej instancji. Ta instancja nie może sprawdzić, kto stworzył aplikację {app}. Po Twojej odpowiedzi telefon przekaże wynik do aplikacji, która na tym telefonie zarejestrowała schemat {host}; jeśli ten sam schemat zarejestrowała inna aplikacja, wynik może trafić do niej. Kontynuuj tylko wtedy, gdy to Ty rozpoczynasz to logowanie na własnym telefonie.", "{app} on mobiilisovellus, joka on rekisteröitynyt itse tähän instanssiin. Tämä instanssi ei voi tarkistaa, kuka on tehnyt sovelluksen {app}. Vastauksesi jälkeen puhelimesi antaa tuloksen tämän puhelimen sovellukselle, joka on rekisteröinyt skeeman {host}; jos toinen sovellus on rekisteröinyt saman skeeman, se voi saada tuloksen. Jatka vain, jos aloitit tämän kirjautumisen itse omalla puhelimellasi.", "{app} är en mobilapp som har registrerat sig själv hos den här instansen. Den här instansen kan inte kontrollera vem som har gjort {app}. När du har svarat lämnar telefonen över resultatet till appen på den här telefonen som har registrerat URL-schemat {host}; om en annan app har registrerat samma URL-schema kan den få det. Fortsätt bara om du själv startade den här inloggningen, på din egen telefon.", "{app} es una aplicación móvil que se registró por sí misma en esta instancia. Esta instancia no puede comprobar quién creó {app}. Cuando respondas, tu teléfono entregará el resultado a la aplicación de este teléfono que registró el esquema {host}; si otra aplicación registró el mismo esquema, podría recibirlo. Continúa solo si fuiste tú quien empezó este inicio de sesión, en tu propio teléfono."]),
    ("consent.who_body_mobile_loopback.neutral", ["{app} says it is a mobile app that registered itself with this instance. It asks for the result to be sent to {host}, which is a program running on this computer, not an app on a phone. This instance cannot verify who made {app}. Only continue if you started this sign-in yourself, on this computer.", "{app} bezeichnet sich als mobile App und hat sich selbst bei dieser Instanz registriert. Das Ergebnis soll an {host} gesendet werden, ein Programm auf diesem Computer, keine App auf einem Telefon. Diese Instanz kann nicht prüfen, wer {app} erstellt hat. Fahren Sie nur fort, wenn Sie diese Anmeldung selbst auf diesem Computer gestartet haben.", "{app} se présente comme une application mobile qui s’est enregistrée elle-même auprès de cette instance. Elle demande que le résultat soit envoyé à {host}, un programme qui s’exécute sur cet ordinateur et non une application sur un téléphone. Cette instance ne peut pas vérifier qui a créé {app}. Ne continuez que si vous avez lancé cette connexion vous-même, sur cet ordinateur.", "{app} przedstawia się jako aplikacja mobilna, która sama zarejestrowała się w tej instancji. Prosi o wysłanie wyniku na adres {host}, czyli do programu działającego na tym komputerze, a nie do aplikacji na telefonie. Ta instancja nie może sprawdzić, kto stworzył aplikację {app}. Kontynuuj tylko wtedy, gdy to Ty rozpoczynasz to logowanie na tym komputerze.", "{app} ilmoittaa olevansa mobiilisovellus, joka on rekisteröitynyt itse tähän instanssiin. Se pyytää lähettämään tuloksen osoitteeseen {host}, eli tällä tietokoneella toimivalle ohjelmalle, ei puhelimen sovellukselle. Tämä instanssi ei voi tarkistaa, kuka on tehnyt sovelluksen {app}. Jatka vain, jos aloitit tämän kirjautumisen itse tällä tietokoneella.", "{app} uppger sig vara en mobilapp som har registrerat sig själv hos den här instansen. Den ber om att resultatet skickas till {host}, som är ett program på den här datorn och inte en app på en telefon. Den här instansen kan inte kontrollera vem som har gjort {app}. Fortsätt bara om du själv startade den här inloggningen, på den här datorn.", "{app} dice ser una aplicación móvil que se registró por sí misma en esta instancia. Pide que el resultado se envíe a {host}, que es un programa que se ejecuta en este ordenador, no una aplicación de un teléfono. Esta instancia no puede comprobar quién creó {app}. Continúa solo si fuiste tú quien empezó este inicio de sesión, en este ordenador."]),
    ("consent.same_name", ["This name is the same as the name of this instance. That does not mean that the application belongs to this instance.", "Die Anwendung heißt genauso wie diese Instanz. Das bedeutet nicht, dass die Anwendung zu dieser Instanz gehört.", "Ce nom est identique au nom de cette instance. Cela ne signifie pas que l’application appartient à cette instance.", "Ta nazwa jest taka sama jak nazwa tej instancji. Nie oznacza to, że aplikacja należy do tej instancji.", "Tämä nimi on sama kuin tämän instanssin nimi. Se ei tarkoita, että sovellus kuuluu tälle instanssille.", "Det här namnet är detsamma som den här instansens namn. Det betyder inte att appen tillhör den här instansen.", "Este nombre es el mismo que el nombre de esta instancia. Eso no significa que la aplicación pertenezca a esta instancia."]),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_text_exists_in_every_language_with_the_same_placeholders() {
        for (key, cols) in CATALOGUE {
            for (i, c) in cols.iter().enumerate() {
                assert!(!c.is_empty(), "{key} is empty in {}", LANGS[i]);
                for ph in ["{app}", "{user}", "{host}", "{days}"] {
                    assert_eq!(
                        cols[0].contains(ph),
                        c.contains(ph),
                        "{key}: placeholder {ph} in {}",
                        LANGS[i]
                    );
                }
            }
        }
    }

    #[test]
    fn language_choice() {
        assert_eq!(pick_lang(Some("de"), Some("fr")), "de");
        assert_eq!(pick_lang(Some("xx"), Some("fi-FI,en;q=0.5")), "fi");
        assert_eq!(pick_lang(None, Some("pl;q=0.3, sv;q=0.8")), "sv");
        assert_eq!(pick_lang(None, None), "en");
        assert_eq!(pick_lang(None, Some("ja")), "en");
    }

    #[test]
    fn untrusted_text_is_escaped() {
        let ctx = FlowCtx {
            id: "f".into(),
            csrf: "c".into(),
            lang: "en".into(),
            client_name: "<script>alert(1)</script>\"'".into(),
            redirect_origin: "https://a.test".into(),
            redirect_host: "a.test".into(),
            redirect_form: RedirectForm::Web,
            user: Some("ada".into()),
            class: crate::client::Class::Mcp,
            groups: vec!["base.user".into(), "x\"><b>".into()],
            preselected: vec![],
            microsoft: false,
            max_days: 90,
            brand: std::sync::Arc::new(Shown::not_set(None)),
        };
        let r = consent_page(&ctx, None);
        assert!(!r.html.contains("<script>") && !r.html.contains("<b>"));
        assert!(r.csp.contains("form-action 'self' https://a.test"));
        assert!(r.csp.contains("default-src 'none'") && !r.csp.contains("unsafe"));
        assert!(
            !r.csp.contains("script-src"),
            "the consent page has no script"
        );
        assert!(!r.html.contains("<script"));
    }

    #[test]
    fn the_sign_in_pages_allow_exactly_one_script_by_hash() {
        let ctx = FlowCtx {
            id: "f".into(),
            csrf: "c".into(),
            lang: "de".into(),
            client_name: "App".into(),
            redirect_origin: "https://a.test".into(),
            redirect_host: "a.test".into(),
            redirect_form: RedirectForm::Web,
            user: None,
            class: crate::client::Class::Mcp,
            groups: vec![],
            preselected: vec![],
            microsoft: false,
            max_days: 90,
            brand: std::sync::Arc::new(Shown::not_set(None)),
        };
        for r in [
            login_page(&ctx, None),
            mfa_page(&ctx, "tok\"en", None, true),
        ] {
            let hash = b64std(&Sha256::digest(PASSKEY_JS.as_bytes()));
            assert!(
                r.csp
                    .contains(&format!("script-src 'sha256-{hash}'; connect-src 'self';"))
            );
            assert!(
                !r.csp.contains("unsafe")
                    && !r.csp.contains("nonce")
                    && r.csp.contains("default-src 'none'")
            );
            assert_eq!(r.html.matches("<script>").count(), 1);
            assert!(r.html.contains(&format!("<script>{PASSKEY_JS}</script>")));
            assert!(r.html.contains("Passkey"));
            assert!(!r.html.contains("tok\"en"), "the token is escaped");
        }
        // Without a passkey for the pending sign-in the second-step page has no script at all.
        let r = mfa_page(&ctx, "t", None, false);
        assert!(!r.html.contains("<script") && !r.csp.contains("script-src"));
    }

    /// E7c: the username field of the sign-in page offers passkeys in its autofill, and the script
    /// asks for that offer (conditional mediation) and sends the name typed with the button.
    #[test]
    fn the_username_field_offers_passkeys_in_its_autofill() {
        let ctx = FlowCtx {
            id: "f".into(),
            csrf: "c".into(),
            lang: "en".into(),
            client_name: "App".into(),
            redirect_origin: "https://a.test".into(),
            redirect_host: "a.test".into(),
            redirect_form: RedirectForm::Web,
            user: None,
            class: crate::client::Class::Mcp,
            groups: vec![],
            preselected: vec![],
            microsoft: false,
            max_days: 90,
            brand: std::sync::Arc::new(Shown::not_set(None)),
        };
        let r = login_page(&ctx, None);
        assert!(r.html.contains("autocomplete=\"username webauthn\""));
        assert!(PASSKEY_JS.contains("mediation:'conditional'"));
        assert!(PASSKEY_JS.contains("body.set('username',name)"));
        // The second step has no username field: its script finds none and offers no autofill.
        assert!(!mfa_page(&ctx, "t", None, true).html.contains("id=\"u\""));
    }

    fn phone_ctx(
        lang: &str,
        class: crate::client::Class,
        user: Option<&str>,
        max_days: u32,
    ) -> FlowCtx {
        FlowCtx {
            id: "f1".into(),
            csrf: "c".into(),
            lang: lang.into(),
            client_name: "App".into(),
            redirect_origin: "org.obop.app:".into(),
            redirect_host: "org.obop.app".into(),
            redirect_form: RedirectForm::Web,
            user: user.map(Into::into),
            class,
            groups: vec!["base.user".into()],
            preselected: vec![],
            microsoft: class.is_mobile(),
            max_days,
            brand: std::sync::Arc::new(Shown::not_set(None)),
        }
    }

    #[test]
    fn the_microsoft_step_and_the_cap_are_worded_in_every_language() {
        // The six texts of the Microsoft step and of the cap are machine-drafted. This does not
        // judge them; it holds every page and every language to the same shape: the link where it
        // belongs, the text of each word, the cap sentence with its number and the periods listed.
        let words = [
            "err.ms_cancelled",
            "err.ms_unavailable",
            "err.ms_busy",
            "err.ms_failed",
            "err.expiry_cap",
            "ms.button",
            "ms.note",
            "consent.cap",
        ];
        for (i, l) in LANGS.iter().enumerate() {
            let mobile = crate::client::Class::Mobile;
            // The sign-in page of a mobile app: the link, and the note beside it.
            let login = login_page(&phone_ctx(l, mobile, None, 90), None).html;
            assert!(
                login.contains("href=\"/oauth/authorize/microsoft?flow=f1\""),
                "{l}"
            );
            assert!(login.contains(&esc(t(l, "ms.button"))), "{l}");
            assert!(login.contains(&esc(t(l, "ms.note"))), "{l}");
            // An MCP client's page has neither.
            let mut mcp = phone_ctx(l, crate::client::Class::Mcp, None, 90);
            mcp.microsoft = false;
            let login = login_page(&mcp, None).html;
            assert!(!login.contains("/oauth/authorize/microsoft"), "{l}");
            assert!(!login.contains(&esc(t(l, "ms.button"))), "{l}");
            // Each word of the step shows its own text, and the texts differ from one another.
            let mut seen = Vec::new();
            for key in [
                "err.ms_cancelled",
                "err.ms_unavailable",
                "err.ms_busy",
                "err.ms_failed",
            ] {
                let page = login_page(&phone_ctx(l, mobile, None, 90), Some(key)).html;
                assert!(page.contains(&esc(t(l, key))), "{l} {key}");
                let text = t(l, key);
                assert!(
                    !seen.contains(&text),
                    "{l}: {key} has the text of another word"
                );
                seen.push(text);
            }
            // A language other than English has a text of its own for every new key.
            if i > 0 {
                for key in words {
                    let cols = CATALOGUE.iter().find(|(k, _)| *k == key).unwrap().1;
                    assert_ne!(cols[i], cols[0], "{l} {key} is still the English text");
                }
            }
            // The consent page of a capped account lists up to the cap and says so; the page of
            // any other account lists 90 and says nothing.
            let capped = consent_page(&phone_ctx(l, mobile, Some("ada"), 30), None).html;
            let periods: Vec<String> = capped
                .split("<option value=\"")
                .skip(1)
                .map(|r| r.chars().take_while(char::is_ascii_digit).collect())
                .collect();
            assert_eq!(periods, ["1", "7", "30"], "{l}");
            assert!(
                capped.contains(&tf(l, "consent.cap", &[("days", "30")])),
                "{l}"
            );
            let free = consent_page(&phone_ctx(l, mobile, Some("bob"), 90), None).html;
            assert_eq!(free.matches("<option value=\"").count(), 4, "{l}");
            assert!(
                !free.contains(&tf(l, "consent.cap", &[("days", "30")])),
                "{l}"
            );
            // The refusal of a longer period is worded too.
            let again = consent_page(
                &phone_ctx(l, mobile, Some("ada"), 30),
                Some("err.expiry_cap"),
            )
            .html;
            assert!(again.contains(&esc(t(l, "err.expiry_cap"))), "{l}");
        }
    }
}
