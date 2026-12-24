// A stand-in for the llmproxy (LiteLLM's key management), for the spec of the paid way
// (tests/paid.spec.ts, D110): one key for each instance, with a budget, a list of models and a rate
// limit. It holds what the control plane asks for and lets no model be called.
//
// It is not LiteLLM and proves nothing about it: it answers the way LiteLLM's documentation of virtual
// keys describes, never tried against a proxy from here. Two things in it are on purpose. A key alias
// that is taken is refused, so a set-up that runs twice cannot end in two funded keys. And a budget of
// `30d` starts again on the first day of the next month at 00:00 UTC, whenever the key was made, which
// is the period every text about the allowance names (docs/ISSUES.md, Z34).
//
// `GET /control/keys` lists the keys by alias with no secret in them, and `GET /control/spend?alias=&usd=`
// says what a key has spent. Nothing here reaches a network beyond loopback. Test code only.
import { createHash, randomBytes } from "node:crypto";
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { llmProxy } from "./env.ts";

type Key = {
  alias: string;
  /** What the proxy names the key by after it was made: the SHA-256 of the secret. */
  token: string;
  models: string[];
  maxBudget: number;
  budgetDuration: string;
  rpmLimit: number;
  metadata: Record<string, unknown>;
  spend: number;
  blocked: boolean;
  resetsAt: string;
};

function firstOfNextMonth(): string {
  const now = new Date();
  return new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth() + 1, 1)).toISOString();
}

export function startLlmProxy(port: number) {
  const keys = new Map<string, Key>();
  const deleted: string[] = [];
  const view = ({ token: _token, ...k }: Key) => k;

  const server = createServer(async (req, res) => {
    const url = new URL(req.url ?? "/", `http://127.0.0.1:${port}`);
    const q = url.searchParams;
    const refuse = (status: number, message: string) =>
      json(res, status, {
        error: { message, type: "bad_request_error", param: null, code: String(status) },
      });
    try {
      if (url.pathname === "/health") return json(res, 200, { ok: true });
      if (url.pathname === "/control/keys")
        return json(res, 200, { keys: [...keys.values()].map(view), deleted });
      if (url.pathname === "/control/spend") {
        const k = [...keys.values()].find((x) => x.alias === q.get("alias"));
        if (!k) return refuse(404, "no key has this alias");
        k.spend = Number(q.get("usd"));
        return json(res, 200, view(k));
      }

      if (req.headers.authorization !== `Bearer ${llmProxy.masterKey}`)
        return refuse(401, "Authentication Error, Invalid proxy server token passed");
      if (req.method === "GET" && url.pathname === "/key/info") {
        const k = keys.get(q.get("key") ?? "");
        if (!k) return refuse(404, "Key not found in database");
        return json(res, 200, {
          key: k.token,
          info: {
            key_alias: k.alias,
            spend: k.spend,
            max_budget: k.maxBudget,
            budget_duration: k.budgetDuration,
            budget_reset_at: k.resetsAt,
            models: k.models,
            blocked: k.blocked,
          },
        });
      }
      if (req.method !== "POST" || !url.pathname.startsWith("/key/"))
        return refuse(404, "Not Found");
      const body = JSON.parse((await readBody(req)) || "{}") as Record<string, unknown>;

      if (url.pathname === "/key/generate") {
        const alias = String(body.key_alias ?? "");
        if ([...keys.values()].some((k) => k.alias === alias))
          return refuse(
            400,
            `Key with alias '${alias}' already exists. Unique key aliases across all keys are required.`,
          );
        if (body.budget_duration !== "30d") return refuse(400, "the stand-in knows 30d only");
        const secret = `sk-${randomBytes(12).toString("base64url")}`;
        const token = createHash("sha256").update(secret).digest("hex");
        keys.set(token, {
          alias,
          token,
          models: (body.models as string[]) ?? [],
          maxBudget: Number(body.max_budget),
          budgetDuration: "30d",
          rpmLimit: Number(body.rpm_limit),
          metadata: (body.metadata as Record<string, unknown>) ?? {},
          spend: 0,
          blocked: false,
          resetsAt: firstOfNextMonth(),
        });
        return json(res, 200, { key: secret, token_id: token, key_alias: alias });
      }
      if (url.pathname === "/key/delete") {
        const tokens = (body.keys as string[] | undefined) ?? [];
        const aliases = (body.key_aliases as string[] | undefined) ?? [];
        const gone = [...keys.values()].filter(
          (k) => tokens.includes(k.token) || aliases.includes(k.alias),
        );
        if (gone.length === 0) return refuse(404, "No matching keys");
        for (const k of gone) {
          keys.delete(k.token);
          deleted.push(k.alias);
        }
        return json(res, 200, { deleted_keys: gone.map((k) => k.token) });
      }
      const k = keys.get(String(body.key ?? ""));
      if (!k) return refuse(404, "Key not found in database");
      if (url.pathname === "/key/block" || url.pathname === "/key/unblock") {
        k.blocked = url.pathname === "/key/block";
        return json(res, 200, { key_alias: k.alias, blocked: k.blocked });
      }
      if (url.pathname === "/key/update") {
        if (Array.isArray(body.models)) k.models = body.models as string[];
        if (body.max_budget !== undefined) k.maxBudget = Number(body.max_budget);
        if (body.rpm_limit !== undefined) k.rpmLimit = Number(body.rpm_limit);
        return json(res, 200, { key: k.token, max_budget: k.maxBudget, models: k.models });
      }
      refuse(404, "Not Found");
    } catch (e) {
      json(res, 500, { error: { message: String(e) } });
    }
  });
  server.listen(port, "127.0.0.1");
  return server;
}

async function readBody(req: IncomingMessage): Promise<string> {
  const chunks: Buffer[] = [];
  for await (const c of req) chunks.push(c as Buffer);
  return Buffer.concat(chunks).toString("utf8");
}

function json(res: ServerResponse, status: number, v: unknown) {
  res.statusCode = status;
  res.setHeader("content-type", "application/json");
  res.end(JSON.stringify(v));
}
