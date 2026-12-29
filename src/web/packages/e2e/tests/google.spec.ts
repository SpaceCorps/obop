// "Continue with Google" on the control plane's sign-up app (a request of the owner, 2026-12-22):
// what a person sees and can do, against the real binary and a stand-in for Google
// (`support/google.ts`, `support/serve.ts gidp` and `google`). The checks of the id token, the
// limits and the account rules are held by the unit tests of `obop-platform`,
// `obop-auth-protocols` and `obop-auth`; this is the button, the round trip through two servers and
// the browser, the words on a refusal, and the binding of the one-time code to the browser that went
// to Google.
//
// The stand-in is stricter than Google on purpose (it refuses a request for more than `openid
// email`, a `login_hint`, an `access_type` or a redirect address that is not the registered one), so
// a change that widens the request fails here. It proves nothing about Google itself.
import type { APIRequestContext, Page } from "@playwright/test";
import { google, googleIdpUrl, googleUrl, trialUrl } from "../support/env.ts";
import { expect, test } from "../support/fixtures.ts";

const INSTANCE_PASSWORD = "e2e instance password 1";
const ACCOUNT_PASSWORD = "e2e account password 1";

const emailFor = (uid: (p: string) => string) => `${uid("person").replace(/ /g, "-")}@example.test`;
// 3 to 30 characters; the slug comes from the name.
const nameFor = (uid: (p: string) => string) => uid("Try").replace(/ /g, "").slice(0, 24);
// Google's own id of an account: digits in practice; the server accepts any printable text.
const subFor = (uid: (p: string) => string) => `1${uid("g").replace(/[^a-z0-9]/gi, "")}`;

/** Who "Google" lets in the next time the control plane asks, and what it does. */
async function whoSignsIn(
  request: APIRequestContext,
  who: {
    email: string;
    sub: string;
    verified?: boolean;
    mode?: "approve" | "deny";
    fault?: "" | "nonce" | "aud" | "expired" | "signature";
  },
) {
  const q = new URLSearchParams({
    email: who.email,
    sub: who.sub,
    verified: who.verified === false ? "0" : "1",
    mode: who.mode ?? "approve",
    fault: who.fault ?? "",
  });
  expect((await request.get(`${googleIdpUrl()}/control?${q}`)).status()).toBe(200);
}

async function continueWithGoogle(page: Page) {
  await page.goto(`${googleUrl()}/app/`);
  await expect(page.getByRole("heading", { name: "Create your account" })).toBeVisible();
  await page.getByRole("link", { name: "Continue with Google" }).click();
}

async function deleteTheInstance(page: Page, name: string) {
  const item = page.locator("ul.instances li", { hasText: name });
  await item.getByRole("button", { name: /Delete/ }).click();
  await page
    .getByRole("alertdialog", { name: "Delete instance?" })
    .getByRole("button", { name: "Delete instance" })
    .click();
  await expect(page.locator("ul.instances li", { hasText: name })).toHaveCount(0);
}

test.describe("what the server offers", () => {
  test("the plans reply says Google is on, and says nothing else about it", async ({ request }) => {
    const plans = await (await request.get(`${googleUrl()}/api/platform/plans`)).json();
    expect(plans.google).toBe(true);
    // The reply is public: neither the client id nor the secret is in it.
    expect(JSON.stringify(plans)).not.toContain(google.clientSecret);
    expect(JSON.stringify(plans)).not.toContain(google.clientId);
  });

  test("a control plane that was not given a Google client has no button, and a browser that asks for Google anyway gets the form", async ({
    page,
    request,
  }) => {
    const plans = await (await request.get(`${trialUrl()}/api/platform/plans`)).json();
    expect(plans.google).toBe(false);
    // A page that was open while Google was switched off still has the button: its two addresses
    // answer a browser with the app and a sentence, never with the JSON of an error.
    for (const path of ["/api/platform/google/start", "/api/platform/google/callback"]) {
      const off = await request.get(`${trialUrl()}${path}`, { maxRedirects: 0 });
      expect(off.status(), path).toBe(303);
      expect(off.headers()["location"], path).toBe("/app/#google_error=unavailable");
    }
    await page.goto(`${trialUrl()}/api/platform/google/start`);
    await expect(page.getByText("Google sign-in is not available right now.")).toBeVisible();
    await expect(page.getByRole("heading", { name: "Create your account" })).toBeVisible();
    await expect(page.getByLabel("Email")).toBeVisible();
    await expect(page.getByRole("link", { name: "Continue with Google" })).toHaveCount(0);
    expect(
      (
        await request.post(`${trialUrl()}/api/platform/google/exchange`, {
          data: { code: "a".repeat(40) },
        })
      ).status(),
    ).toBe(404);
  });
});

test.describe("a new person continues with Google", () => {
  test("starts a trial with the suggested company and no instance password", async ({
    page,
    request,
    uid,
  }) => {
    await whoSignsIn(request, {
      email: emailFor(uid).replace("example.test", "mail.north-star.co.uk"),
      sub: subFor(uid),
    });
    await continueWithGoogle(page);
    await expect(page.getByRole("textbox", { name: "Name", exact: true })).toHaveValue(
      "North Star",
    );
    await expect(page.getByLabel("Password for the instance")).toHaveCount(0);
    const created = page.waitForRequest(
      (r) => r.method() === "POST" && r.url().endsWith("/api/platform/instances"),
    );
    await page.getByRole("button", { name: "Start free trial" }).click();
    expect((await created).postDataJSON()).toEqual({
      name: "North Star",
      plan: "trial",
      autonomy: 2,
    });
    const item = page.locator("ul.instances li", { hasText: "North Star" });
    await expect(item.getByRole("button", { name: "Open back office" })).toBeVisible();
    await deleteTheInstance(page, "North Star");
  });

  test("gets an account without a password, chooses one for the instance, and comes back to the same account", async ({
    page,
    request,
    uid,
  }) => {
    const email = emailFor(uid);
    const sub = subFor(uid);
    const name = nameFor(uid);
    await whoSignsIn(request, { email, sub });

    await continueWithGoogle(page);
    await expect(page.getByRole("heading", { name: "Your instances" })).toBeVisible();
    // The code of the return is spent and is not left in the address, the history or a copied link.
    expect(new URL(page.url()).hash).toBe("");
    expect(page.url()).not.toContain("google=");
    await expect(
      page.getByText("Use Google to sign in here, then select “Open back office”."),
    ).toBeVisible();

    // What the control plane asked Google for: the identity and the address, nothing more.
    const asked = await (await request.get(`${googleIdpUrl()}/control/last`)).json();
    expect(asked.authorization).toEqual({
      scope: "openid email",
      response_type: "code",
      code_challenge_method: "S256",
      prompt: "select_account",
      access_type: null,
      login_hint: null,
      has_nonce: "yes",
      has_state: "yes",
      redirect_uri: `${googleUrl()}/api/platform/google/callback`,
    });
    expect(asked.token).toEqual({
      grant_type: "authorization_code",
      client_id_ok: true,
      secret_ok: true,
      redirect_uri_ok: true,
      has_verifier: true,
    });

    // Whose session it is: a person can have more than one Google account.
    await expect(page.getByText(`Signed in as ${email}.`)).toBeVisible();

    // A direct login remains available as an opt-in.
    await page.getByRole("checkbox", { name: /Add a password/ }).check();
    const sent: string[] = [];
    page.on("request", (r) => {
      if (r.method() === "POST" && r.url().endsWith("/api/platform/instances")) sent.push(r.url());
    });
    await page.getByRole("textbox", { name: "Name", exact: true }).fill(name);
    await page.getByLabel("Password for the instance").fill(INSTANCE_PASSWORD);
    await page.getByLabel("Confirm password").fill(`${INSTANCE_PASSWORD} typo`);
    await page.getByLabel("Confirm password").blur();
    await expect(page.getByText("The passwords do not match.")).toBeVisible();
    await page.getByRole("button", { name: "Start free trial" }).click();
    // The form puts the person in the box that is wrong, and nothing was sent.
    await expect(page.getByLabel("Confirm password")).toBeFocused();
    expect(sent).toEqual([]);
    await page.getByLabel("Confirm password").fill(INSTANCE_PASSWORD);
    await page.getByRole("button", { name: "Start free trial" }).click();

    const item = page.locator("ul.instances li", { hasText: name });
    await expect(item.getByRole("link", { name: /^https:\/\/.*\.fake\.test$/ })).toBeVisible();
    expect(sent).toHaveLength(1);
    await expect(item.getByRole("button", { name: "Open back office" })).toBeVisible();
    await expect(item).toContainText("Free trial");
    // The password is not shown again, and the boxes are empty for the next instance.
    await expect(page.getByLabel("Password for the instance")).toHaveCount(0);
    await expect(page.getByText(INSTANCE_PASSWORD)).toHaveCount(0);

    // Signing out and continuing with Google again is the same account: the instance is there.
    await page.getByRole("button", { name: "Sign out" }).click();
    await expect(page.getByRole("heading", { name: "Create your account" })).toBeVisible();
    await page.getByRole("link", { name: "Continue with Google" }).click();
    await expect(page.getByRole("heading", { name: "Your instances" })).toBeVisible();
    await expect(page.locator("ul.instances li", { hasText: name })).toHaveCount(1);

    await deleteTheInstance(page, name);
  });

  test("ends up signed in at the site's own address when they began at another name of it", async ({
    page,
    request,
    uid,
  }) => {
    await whoSignsIn(request, { email: emailFor(uid), sub: subFor(uid) });
    // The control plane says it is 127.0.0.1 (OBOP_PUBLIC_URL), and Google brings everybody back
    // there. `localhost` is another name of it, as www.obop.dev is of obop.dev: a cookie that was
    // set there would not come along.
    await page.goto(`${googleUrl().replace("127.0.0.1", "localhost")}/app/`);
    await page.getByRole("link", { name: "Continue with Google" }).click();
    await expect(page.getByRole("heading", { name: "Your instances" })).toBeVisible();
    expect(new URL(page.url()).origin).toBe(googleUrl());
  });
});

test.describe("when Google does not give a person in", () => {
  test("a person who says no is told so, and no account is made", async ({
    page,
    request,
    uid,
  }) => {
    const email = emailFor(uid);
    await whoSignsIn(request, { email, sub: subFor(uid), mode: "deny" });
    await continueWithGoogle(page);
    await expect(page.getByText("Google sign-in was cancelled.")).toBeVisible();
    await expect(page.getByRole("heading", { name: "Your instances" })).toHaveCount(0);
    // The fragment is read once and taken out of the address.
    expect(new URL(page.url()).hash).toBe("");
    // The form is still there, and the email is free: it can be made with a password.
    await expect(page.getByRole("link", { name: "Continue with Google" })).toBeVisible();
    const up = await request.post(`${googleUrl()}/api/platform/signup`, {
      data: { email, password: ACCOUNT_PASSWORD },
    });
    expect(up.status()).toBe(200);
  });

  test("an address that Google has not confirmed is not accepted, and says why", async ({
    page,
    request,
    uid,
  }) => {
    const email = emailFor(uid);
    await whoSignsIn(request, { email, sub: subFor(uid), verified: false });
    await continueWithGoogle(page);
    await expect(
      page.getByText("Google has not confirmed this email address, so it cannot be used here."),
    ).toBeVisible();
    await expect(page.getByRole("heading", { name: "Your instances" })).toHaveCount(0);
    const up = await request.post(`${googleUrl()}/api/platform/signup`, {
      data: { email, password: ACCOUNT_PASSWORD },
    });
    expect(up.status(), "no account was made for the unconfirmed address").toBe(200);
  });

  test("a token that is wrong in any one way is refused with a plain sentence, and no account is made", async ({
    page,
    request,
    uid,
  }) => {
    const email = emailFor(uid);
    // For another sign-in (nonce), for another app (aud), expired, and signed by a key Google does
    // not publish: each one must end the same way, with nothing about why on the screen.
    for (const fault of ["nonce", "aud", "expired", "signature"] as const) {
      await whoSignsIn(request, { email, sub: subFor(uid), fault });
      await continueWithGoogle(page);
      await expect(
        page.getByText("Google sign-in did not work. Try again, or use your email and password."),
        fault,
      ).toBeVisible();
      await expect(page.getByRole("heading", { name: "Your instances" })).toHaveCount(0);
    }
    const up = await request.post(`${googleUrl()}/api/platform/signup`, {
      data: { email, password: ACCOUNT_PASSWORD },
    });
    expect(up.status(), "no account was made by a refused token").toBe(200);
  });

  test("an account that already exists with the same address is not taken over", async ({
    page,
    request,
    uid,
  }) => {
    const email = emailFor(uid);
    const up = await request.post(`${googleUrl()}/api/platform/signup`, {
      data: { email, password: ACCOUNT_PASSWORD },
    });
    expect(up.status()).toBe(200);

    await whoSignsIn(request, { email, sub: subFor(uid) });
    await continueWithGoogle(page);
    await expect(
      page.getByText(
        "An account with this email address already exists. Sign in with its email and password.",
      ),
    ).toBeVisible();
    await expect(page.getByRole("heading", { name: "Your instances" })).toHaveCount(0);

    // Its password still works, and it is the person's own way in: the form is that one already.
    await expect(page.getByRole("heading", { name: "Sign in", exact: true })).toBeVisible();
    await page.getByLabel("Email").fill(email);
    await page.getByLabel("Password").fill(ACCOUNT_PASSWORD);
    await page.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(page.getByRole("heading", { name: "Your instances" })).toBeVisible();
    await expect(
      page.getByText("Sign in to an instance with the same email and password."),
    ).toBeVisible();
  });
});

test.describe("the one-time code", () => {
  test("is worth nothing without the cookie of the browser that went to Google, and works once", async ({
    playwright,
    request,
    uid,
  }) => {
    const email = emailFor(uid);
    await whoSignsIn(request, { email, sub: subFor(uid) });
    // Two browsers, each with a cookie jar of its own.
    const mine = await playwright.request.newContext();
    const other = await playwright.request.newContext();
    /** A walk to the point where Google has sent the browser back: the code in the fragment. */
    async function walk(browser: APIRequestContext): Promise<string> {
      const start = await browser.get(`${googleUrl()}/api/platform/google/start`, {
        maxRedirects: 0,
      });
      expect(start.status()).toBe(303);
      // The cookie that binds the sign-in to this browser: HttpOnly, for the Google routes only.
      const cookie = start.headers()["set-cookie"] ?? "";
      expect(cookie).toMatch(/^obop_google_[0-9a-f]{12}=[0-9a-f]{64}; /);
      expect(cookie).toContain("HttpOnly");
      expect(cookie).toContain("SameSite=Lax");
      expect(cookie).toContain("Path=/api/platform/google");
      const toGoogle = start.headers()["location"]!;
      expect(toGoogle.startsWith(`${googleIdpUrl()}/o/oauth2/v2/auth?`)).toBe(true);
      const answer = await browser.get(toGoogle, { maxRedirects: 0 });
      expect(answer.status()).toBe(302);
      const back = await browser.get(answer.headers()["location"]!, { maxRedirects: 0 });
      expect(back.status()).toBe(303);
      expect(back.headers()["cache-control"]).toContain("no-store");
      const to = back.headers()["location"]!;
      const m = /^\/app\/#google=([A-Za-z0-9_-]{1,128})$/.exec(to);
      expect(m, `the return goes to the sign-up app with a code: ${to}`).not.toBeNull();
      return m![1]!;
    }
    const spend = (browser: APIRequestContext, code: string) =>
      browser.post(`${googleUrl()}/api/platform/google/exchange`, { data: { code } });
    try {
      // A code that was seen by somebody else (it sat in the fragment of an address) does not open
      // anything for them, and it is spent: the person it was for cannot use it either.
      const seen = await walk(mine);
      expect((await spend(other, seen)).status()).toBe(401);
      expect((await spend(mine, seen)).status()).toBe(401);

      // The browser that went to Google spends its code once.
      const code = await walk(mine);
      const done = await spend(mine, code);
      expect(done.status()).toBe(200);
      const body = (await done.json()) as { token?: string };
      expect(body.token, "a session token").toMatch(/^.{20,}$/);
      expect((await spend(mine, code)).status()).toBe(401);

      // The session it gave is the account's: the same address.
      const who = await mine.get(`${googleUrl()}/api/platform/me`, {
        headers: { authorization: `Bearer ${body.token}` },
      });
      expect(who.status()).toBe(200);
      expect(await who.json()).toEqual({
        email,
        password: false,
        provider: "google",
        owner_login: true,
      });
    } finally {
      await mine.dispose();
      await other.dispose();
    }
  });

  test("is not answered to a script that is not a browser's page", async ({ request }) => {
    // A page that asks for the start address as an image or a script (not a navigation) is refused.
    const r = await request.get(`${googleUrl()}/api/platform/google/start`, {
      headers: { "sec-fetch-mode": "no-cors", "sec-fetch-dest": "image" },
      maxRedirects: 0,
    });
    expect(r.status()).toBe(400);
  });
});
