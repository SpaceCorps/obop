// Stories of the AI assistant of the back office (D110): the autonomy slider, the model picker, the
// session list, a proposal card, a conversation, the questions card and the whole panel. The pieces are the back office's own
// components (`web/apps/backoffice/src/ai`), drawn from plain props; the panel runs against a stub
// of `fetch` that answers the AI commands, so nothing here needs a server.
import "../../../../packages/ui/src/styles.css";
import "../../../backoffice/src/style.css";
import type { Meta, StoryObj } from "@storybook/react-vite";
import { useEffect, useState } from "react";
import type { AiMessage, AiSession, AiStatus, Autonomy } from "../../../backoffice/src/ai/aiApi.ts";
import { AiPanel } from "../../../backoffice/src/ai/AiPanel.tsx";
import { AutonomySlider } from "../../../backoffice/src/ai/AutonomySlider.tsx";
import { ModelPicker } from "../../../backoffice/src/ai/ModelPicker.tsx";
import { Questions } from "../../../backoffice/src/ai/Questions.tsx";
import type { AiQuestion } from "../../../backoffice/src/ai/questions.ts";
import {
  AllowanceMeter,
  Message,
  ProposalCard,
  SessionList,
  Working,
} from "../../../backoffice/src/ai/parts.tsx";

const meta = { title: "Back office/AI assistant", parameters: { layout: "padded" } } satisfies Meta;
export default meta;
type Story = StoryObj<typeof meta>;

const ago = (ms: number) => new Date(Date.now() - ms).toISOString();
const SESSIONS: AiSession[] = [
  { id: "s1", title: "Raise the price of the Standard plan", updated_at: ago(60e3) },
  { id: "s2", title: "Which invoices are overdue?", updated_at: ago(3 * 3600e3) },
  { id: "s3", title: "Draft a quote for Acme", updated_at: ago(26 * 3600e3) },
  { id: "s4", title: "Import contacts from CSV", updated_at: ago(3 * 86400e3), archived: true },
  { id: "s5", title: "Set up the VAT accounts", updated_at: ago(40 * 86400e3) },
];
const CHAT: AiMessage[] = [
  { id: "a", role: "user", content: "Raise the price of the Standard plan by 5 percent." },
  {
    id: "b",
    role: "assistant",
    content:
      "I found the product “Standard plan” (49.00 EUR) and proposed the new price of 51.45 EUR. It waits in your approvals inbox until you approve it.",
    tool_calls: [
      { id: "c1", name: "product__search", input: { query: "Standard plan" }, status: "ok" },
      {
        id: "c2",
        name: "product__update",
        input: { id: "p_12", price: "51.45" },
        status: "proposed",
        plan_id: "plan-1",
      },
    ],
    plan_ids: ["plan-1"],
  },
];
/** What the tools answered, by the id of the call (the `tool` rows of the chat). */
const OUTPUTS = { c1: JSON.stringify({ rows: 1 }) };

function Slider({ start = 2 as Autonomy }: { start?: Autonomy }) {
  const [level, setLevel] = useState<Autonomy>(start);
  return (
    <div style={{ maxInlineSize: "30rem" }}>
      <AutonomySlider value={level} onChange={setLevel} />
    </div>
  );
}

/** The four stops; the default is Assistant. Arrow keys, Home and End work. */
export const Slider_Assistant: Story = { render: () => <Slider /> };
export const Slider_ReadOnly: Story = { render: () => <Slider start={0} /> };
export const Slider_Full: Story = { render: () => <Slider start={3} /> };
export const Slider_Disabled: Story = {
  render: () => (
    <div style={{ maxInlineSize: "30rem" }}>
      <AutonomySlider value={1} onChange={() => {}} disabled />
    </div>
  ),
};

/** A change the assistant proposed; the card only opens the approvals inbox. */
export const Proposal: Story = {
  render: () => (
    <div style={{ display: "grid", gap: "1rem", maxInlineSize: "40rem" }}>
      <ProposalCard planId="plan-1" state="waiting" />
      <ProposalCard planId="plan-2" state="approved" />
      <ProposalCard planId="plan-3" state="rejected" />
      <ProposalCard planId="plan-4" />
    </div>
  ),
};

export const Conversation: Story = {
  render: () => (
    <div style={{ display: "grid", gap: "1rem", maxInlineSize: "40rem" }}>
      {CHAT.map((m) => (
        <Message
          key={m.id}
          m={m}
          outputs={OUTPUTS}
          plans={{ "plan-1": "waiting" }}
          last={m.role === "assistant"}
          records={
            m.role === "assistant"
              ? [{ href: "#/product/product", title: "Products", changed: false }]
              : []
          }
        />
      ))}
    </div>
  ),
};

/** A turn that is running: the steps it has done are open, and the line under them says that it works. */
export const TurnRunning: Story = {
  render: () => (
    <div style={{ display: "grid", gap: "1rem", maxInlineSize: "40rem" }}>
      <Message m={CHAT[0]!} />
      <Message m={{ ...CHAT[1]!, content: "", plan_ids: [] }} outputs={OUTPUTS} live />
      <Working turn={{ since: Date.now() - 12_000, stopping: false, stopFailed: false }} />
      <Working turn={{ since: Date.now() - 14_000, stopping: true, stopFailed: false }} />
      <Working turn={{ since: Date.now() - 16_000, stopping: false, stopFailed: true }} />
    </div>
  ),
};

/** Turns that ended without an answer: what happened, what became of the records, and another try. */
export const TurnWithoutAnswer: Story = {
  render: () => (
    <div style={{ display: "grid", gap: "1rem", maxInlineSize: "40rem" }}>
      {(
        [
          ["stopped", "You stopped this answer. Nothing was changed."],
          [
            "failed",
            "The AI service took too long to answer. Try again, or ask for something smaller. Changed before it stopped: product__update.",
          ],
          [
            "capped",
            "I stopped before finishing: this request took more steps than one answer may. Ask me again with a narrower request.",
          ],
        ] as const
      ).map(([note, content]) => (
        <Message
          key={note}
          m={{ id: note, role: "assistant", content, note }}
          last
          onRetry={() => {}}
        />
      ))}
    </div>
  ),
};

const MODELS = ["claude-sonnet-5-6", "claude-haiku-5-5", "claude-opus-5-6"];

function Picker({ disabled }: { disabled?: boolean }) {
  const [model, setModel] = useState(MODELS[0]!);
  return (
    <div style={{ minBlockSize: "16rem" }}>
      <ModelPicker models={MODELS} value={model} onPick={setModel} disabled={disabled} />
    </div>
  );
}

/** The model of the chat: a menu of what the instance may use, with what tells each family apart. */
export const Models: Story = { render: () => <Picker /> };
export const Models_WhileATurnRuns: Story = { render: () => <Picker disabled /> };

const ASKED: AiQuestion[] = [
  {
    header: "Colour",
    question: "Which colour should the new sign be?",
    options: [
      { label: "Blue", description: "The colour the shop already uses" },
      { label: "Green", description: "A calmer look" },
    ],
  },
  {
    header: "Extras",
    question: "What should come with the sign?",
    multiple: true,
    options: [
      { label: "A frame", description: "Aluminium, silver" },
      { label: "A light", description: "For the evenings" },
      { label: "A stand", description: "To put it on the pavement" },
    ],
  },
];

function Asked({ questions }: { questions: readonly AiQuestion[] }) {
  const [said, setSaid] = useState("");
  return (
    <div style={{ display: "grid", gap: "1rem", maxInlineSize: "34rem" }}>
      <Questions questions={questions} onAnswer={setSaid} />
      {said && <pre>{said}</pre>}
    </div>
  );
}

/** One question with one choice: a click on an option answers it. */
export const Questions_OneChoice: Story = { render: () => <Asked questions={ASKED.slice(0, 1)} /> };
/** Several questions: a choice or words of one's own for each, then "Send answers". */
export const Questions_Several: Story = { render: () => <Asked questions={ASKED} /> };
/** Once answered, the questions are only read. */
export const Questions_Answered: Story = {
  render: () => (
    <div style={{ maxInlineSize: "34rem" }}>
      <Questions questions={ASKED} />
    </div>
  ),
};

function List({ busy }: { busy?: boolean }) {
  const [q, setQ] = useState("");
  const rows = SESSIONS.filter((s) => s.title.toLowerCase().includes(q.toLowerCase()));
  return (
    <div style={{ inlineSize: "22rem", blockSize: "30rem", display: "flex" }}>
      <SessionList
        rows={rows}
        working={busy ? { s1: true } : undefined}
        unread={busy ? { s3: true } : undefined}
        activeId="s2"
        query={q}
        onQuery={setQ}
        onOpen={() => {}}
        onRename={() => {}}
        onArchive={() => {}}
        onDelete={() => {}}
      />
    </div>
  );
}

/** The history, grouped by day, with search; each chat has a menu (rename, archive, delete). */
export const History: Story = { render: () => <List /> };
/** One chat has a turn running, another an answer that has not been opened. */
export const History_BusyAndUnread: Story = { render: () => <List busy /> };

export const Allowance: Story = {
  render: () => (
    <div style={{ display: "grid", gap: "1rem", maxInlineSize: "30rem" }}>
      <AllowanceMeter allowance={{ spent_usd: 1.2, limit_usd: 4, resets_at: "2027-01-01" }} />
      <AllowanceMeter allowance={{ spent_usd: 3.4, limit_usd: 4, resets_at: "2027-01-01" }} />
      <AllowanceMeter allowance={{ spent_usd: 4, limit_usd: 4, resets_at: "2027-01-01" }} />
    </div>
  ),
};

/** `fetch` answers the AI commands from memory while the story is on screen. */
function useStubbedServer() {
  const [ready, setReady] = useState(false);
  useEffect(() => {
    const real = globalThis.fetch;
    globalThis.fetch = (async (url: RequestInfo | URL, init?: RequestInit) => {
      const text = typeof url === "string" ? url : url instanceof URL ? url.href : url.url;
      const m = /\/api\/(ai|ai_session|ai_message)\/([a-z_]+)/.exec(text);
      if (!m) return real(url, init);
      const body = typeof init?.body === "string" ? JSON.parse(init.body) : {};
      const value =
        `${m[1]}.${m[2]}` === "ai_session.list"
          ? SESSIONS.map((s) => ({ ...s, modified_at: s.updated_at }))
          : `${m[1]}.${m[2]}` === "ai_message.list"
            ? body.filter?.[0]?.value === "s1"
              ? CHAT
              : []
            : `${m[1]}.${m[2]}` === "ai.send"
              ? { status: "ok", messages: [], plan_ids: [] }
              : {};
      return new Response(JSON.stringify({ value }), {
        headers: { "content-type": "application/json" },
      });
    }) as typeof fetch;
    setReady(true);
    return () => void (globalThis.fetch = real);
  }, []);
  return ready;
}

function Panel({ status }: { status: AiStatus }) {
  const ready = useStubbedServer();
  const [s, setS] = useState(status);
  return ready ? (
    <div style={{ inlineSize: "min(40rem, 100%)", blockSize: "40rem", display: "flex" }}>
      <AiPanel token="story" status={s} layout="sheet" onClose={() => {}} onStatus={setS} />
    </div>
  ) : null;
}

const STATUS: AiStatus = { enabled: true, configured: true, autonomy: 2 };

export const PanelEmpty: Story = { render: () => <Panel status={STATUS} /> };
/** With more than one model the header offers the choice. */
export const PanelWithModels: Story = {
  render: () => <Panel status={{ ...STATUS, model: MODELS[0], models: MODELS }} />,
};
export const PanelWithAllowance: Story = {
  render: () => (
    <Panel
      status={{
        ...STATUS,
        allowance: { spent_usd: 3.3, limit_usd: 4, resets_at: "2027-01-01" },
      }}
    />
  ),
};
export const PanelAllowanceUsed: Story = {
  render: () => (
    <Panel
      status={{
        ...STATUS,
        allowance: { spent_usd: 4, limit_usd: 4, resets_at: "2999-01-01" },
      }}
    />
  ),
};
export const PanelNotSetUp: Story = {
  render: () => <Panel status={{ ...STATUS, configured: false }} />,
};
