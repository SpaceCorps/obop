// A stand-in for Google's sign-in endpoints, for the "Continue with Google" specs of the control
// plane (tests/google.spec.ts): the authorization endpoint, the token endpoint with PKCE and the
// client secret checked, and the key set. It signs id tokens with a key it makes when it starts.
//
// It is not Google and proves nothing about Google: it speaks the protocol the way Google's
// documentation describes it (general knowledge, never tried against Google from here). It is also
// stricter than Google in one way on purpose: it refuses an authorization request that asks for more
// than the control plane should (a `profile` or `offline_access` scope, a `login_hint`, an
// `access_type`), or whose `redirect_uri` is not exactly the one registered, so a change that widens
// the request fails a spec instead of surprising a person.
//
// The person who "signs in" is chosen by the spec before the browser is sent: `GET /control?email=
// &sub=&verified=0|1&mode=approve|deny&fault=&hd=` sets who the next authorization is for and what it
// does (`deny` is a person who says no; `fault` makes the id token wrong in one way: `nonce`,
// `aud`, `expired` or `signature`). `GET /control/last` says what the last requests asked for, with
// no secret in it. Nothing here reaches a network beyond loopback. Test code only.
import { createHash, generateKeyPairSync, randomBytes, sign } from "node:crypto";
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { google } from "./env.ts";

const KID = "e2e-google-key-1";

const b64url = (b: Buffer | string) => Buffer.from(b).toString("base64url");

function page(res: ServerResponse, status: number, body: string) {
  res.statusCode = status;
  res.setHeader("content-type", "text/html; charset=utf-8");
  res.setHeader("cache-control", "no-store");
  res.end(
    `<!doctype html><meta charset="utf-8"><title>Stand-in for Google sign-in</title><body style="font:16px system-ui;max-width:32rem;margin:10vh auto"><h1>Stand-in for Google sign-in</h1>${body}`,
  );
}

function json(res: ServerResponse, status: number, v: unknown) {
  res.statusCode = status;
  res.setHeader("content-type", "application/json");
  res.setHeader("cache-control", "no-store");
  res.end(JSON.stringify(v));
}

async function readBody(req: IncomingMessage): Promise<string> {
  const chunks: Buffer[] = [];
  for await (const c of req) chunks.push(c as Buffer);
  return Buffer.concat(chunks).toString("utf8");
}

type Fault = "" | "nonce" | "aud" | "expired" | "signature";
/** Who the next authorization is for, and what it does. */
/** `hd` is the Google Workspace domain of the account; empty (a personal account): no such claim. */
type Next = {
  email: string;
  sub: string;
  verified: boolean;
  approve: boolean;
  fault: Fault;
  hd: string;
};
type Issued = {
  email: string;
  sub: string;
  verified: boolean;
  fault: Fault;
  hd: string;
  nonce: string;
  challenge: string;
  redirectUri: string;
};

export function startGoogle(port: number, redirectUri: string) {
  const origin = `http://127.0.0.1:${port}`;
  const { publicKey, privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
  const jwk = publicKey.export({ format: "jwk" }) as { n: string; e: string };
  // A second key the stand-in never publishes: a token signed with it must be refused.
  const other = generateKeyPairSync("rsa", { modulusLength: 2048 }).privateKey;
  const codes = new Map<string, Issued>();
  let next: Next = {
    email: "nobody@example.test",
    sub: "1000000000000000000000",
    verified: true,
    approve: true,
    fault: "",
    hd: "",
  };
  // What the control plane asked for, for the specs; never a secret or a code.
  const last: {
    authorizations: number;
    authorization: Record<string, string | null> | null;
    tokenCalls: number;
    token: Record<string, string | boolean | null> | null;
  } = { authorizations: 0, authorization: null, tokenCalls: 0, token: null };

  const idToken = (i: Issued): string => {
    const now = Math.floor(Date.now() / 1000);
    const accessToken = "e2e-access-token-the-server-must-not-keep";
    const header = { alg: "RS256", typ: "JWT", kid: KID };
    // The claims of Google's id token for the scopes `openid email`: no name, no picture.
    const claims: Record<string, unknown> = {
      iss: "https://accounts.google.com",
      azp: google.clientId,
      aud: i.fault === "aud" ? "another-client.apps.googleusercontent.com" : google.clientId,
      sub: i.sub,
      email: i.email,
      email_verified: i.verified,
      at_hash: b64url(createHash("sha256").update(accessToken).digest().subarray(0, 16)),
      nonce: i.fault === "nonce" ? `${i.nonce}-another-flow` : i.nonce,
      iat: now,
      exp: i.fault === "expired" ? now - 3600 : now + 3600,
      ...(i.hd ? { hd: i.hd } : {}),
    };
    const input = `${b64url(JSON.stringify(header))}.${b64url(JSON.stringify(claims))}`;
    const signer = i.fault === "signature" ? other : privateKey;
    return `${input}.${b64url(sign("RSA-SHA256", Buffer.from(input), signer))}`;
  };

  const server = createServer(async (req, res) => {
    const url = new URL(req.url ?? "/", origin);
    const path = url.pathname;
    try {
      if (path === "/health") return json(res, 200, { ok: true });
      // The next person to sign in, for the specs.
      if (path === "/control") {
        const q = url.searchParams;
        next = {
          email: q.get("email") ?? next.email,
          sub: q.get("sub") ?? next.sub,
          verified: q.has("verified") ? q.get("verified") === "1" : next.verified,
          approve: q.has("mode") ? q.get("mode") !== "deny" : next.approve,
          fault: q.has("fault") ? ((q.get("fault") ?? "") as Fault) : next.fault,
          hd: q.get("hd") ?? next.hd,
        };
        return json(res, 200, next);
      }
      if (path === "/control/last") return json(res, 200, last);
      // Browsers ask for an icon; an empty answer keeps the console guard of the specs quiet.
      if (path === "/favicon.ico") {
        res.statusCode = 204;
        return void res.end();
      }

      // Google's key set: what the control plane fetches to check the signature.
      if (req.method === "GET" && path === "/oauth2/v3/certs")
        return json(res, 200, {
          keys: [{ kty: "RSA", alg: "RS256", use: "sig", kid: KID, n: jwk.n, e: jwk.e }],
        });

      // Where the control plane sends the browser: the stand-in answers at once as the person would.
      if (req.method === "GET" && path === "/o/oauth2/v2/auth") {
        const q = url.searchParams;
        const scopes = (q.get("scope") ?? "").split(" ");
        last.authorizations += 1;
        last.authorization = {
          scope: q.get("scope"),
          response_type: q.get("response_type"),
          code_challenge_method: q.get("code_challenge_method"),
          prompt: q.get("prompt"),
          access_type: q.get("access_type"),
          login_hint: q.get("login_hint"),
          has_nonce: q.get("nonce") ? "yes" : null,
          has_state: q.get("state") ? "yes" : null,
          redirect_uri: q.get("redirect_uri"),
        };
        const bad =
          q.get("client_id") !== google.clientId ||
          q.get("response_type") !== "code" ||
          !scopes.includes("openid") ||
          !scopes.includes("email") ||
          scopes.some((s) => s !== "openid" && s !== "email") ||
          q.get("code_challenge_method") !== "S256" ||
          !/^[A-Za-z0-9_-]{43}$/.test(q.get("code_challenge") ?? "") ||
          !q.get("nonce") ||
          !q.get("state") ||
          q.has("access_type") ||
          q.has("login_hint");
        if (bad) return page(res, 400, "<p>Error 400: invalid_request.</p>");
        if (q.get("redirect_uri") !== redirectUri)
          return page(res, 400, "<p>Error 400: redirect_uri_mismatch.</p>");
        const back = new URL(redirectUri);
        if (next.approve) {
          const code = `4/0A-${randomBytes(24).toString("hex")}`;
          codes.set(code, {
            email: next.email,
            sub: next.sub,
            verified: next.verified,
            fault: next.fault,
            hd: next.hd,
            nonce: q.get("nonce")!,
            challenge: q.get("code_challenge")!,
            redirectUri,
          });
          back.searchParams.set("code", code);
        } else back.searchParams.set("error", "access_denied");
        back.searchParams.set("state", q.get("state")!);
        res.statusCode = 302;
        res.setHeader("location", back.toString());
        res.setHeader("cache-control", "no-store");
        return void res.end();
      }

      if (req.method === "POST" && path === "/token") {
        const f = new URLSearchParams(await readBody(req));
        const i = codes.get(f.get("code") ?? "");
        codes.delete(f.get("code") ?? "");
        last.tokenCalls += 1;
        last.token = {
          grant_type: f.get("grant_type"),
          client_id_ok: f.get("client_id") === google.clientId,
          secret_ok: f.get("client_secret") === google.clientSecret,
          redirect_uri_ok: f.get("redirect_uri") === redirectUri,
          has_verifier: f.get("code_verifier") ? true : false,
        };
        const ok =
          i &&
          f.get("grant_type") === "authorization_code" &&
          f.get("client_id") === google.clientId &&
          f.get("client_secret") === google.clientSecret &&
          f.get("redirect_uri") === i.redirectUri &&
          createHash("sha256")
            .update(f.get("code_verifier") ?? "")
            .digest("base64url") === i.challenge;
        if (!ok || !i)
          return json(res, 400, { error: "invalid_grant", error_description: "Bad Request" });
        return json(res, 200, {
          access_token: "e2e-access-token-the-server-must-not-keep",
          expires_in: 3599,
          scope: "openid https://www.googleapis.com/auth/userinfo.email",
          token_type: "Bearer",
          id_token: idToken(i),
        });
      }
      json(res, 404, { error: "not found" });
    } catch (e) {
      json(res, 500, { error: String(e) });
    }
  });
  server.listen(port, "127.0.0.1");
  return server;
}
