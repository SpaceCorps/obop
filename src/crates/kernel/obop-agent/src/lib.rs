//! The in-app agent (D110, docs/spec/hosted-ai.md section 4).
//!
//! The agent is a principal that uses the command catalogue and nothing else: each turn runs as the
//! signed-in person's assistant (`<person>/assistant`, an agent of that person and a principal of
//! its own beside their agent tokens, D118), narrowed to the groups of the tools the autonomy
//! level offers, through the one `Dispatcher`, so permissions, masking, field limits, the audit
//! log and the approvals inbox (D97) are the ordinary ones. At the levels that propose, a change
//! is stored as a plan and waits for a person; the agent never approves, and users, keys, tokens,
//! billing, HR and credit scoring are never among its tools.
//!
//! - [`llm`]: the model client (`AnthropicLlm` for the Messages API of the llmproxy, `FakeLlm`
//!   for tests).
//! - [`catalogue`]: the tools of a turn, from the generator that MCP uses.
//! - [`brief`]: the tools in as few words as the model needs (D118).
//! - [`ask`]: the tool `ask_user`, questions with options that the person answers by clicking.
//! - [`cut`]: what is kept of a tool's answer that is too long.
//! - [`chat`]: a chat's storage: keyed reads, the step written under the chat's lock, the lease of
//!   a running turn, the history a retry replays, the delete.
//! - [`egress`]: the instance's data-flow policies, asked before every call to the model, and the
//!   turn's row in the data flow log.
//! - [`places`]: how many turns the whole instance runs at once, and who is next (D118).
//! - [`stop`]: the mark that stops a running turn (`ai.stop`).
//! - [`turn`]: the loop with its caps.
//! - [`vault`]: the mask vault of a chat, sealed, one per chat.
//! - [`settings`]: `OBOP_AI*` and the `ai` settings (`enabled`, `autonomy`, `disabled_modules`).
//! - [`module`]: the built-in module `ai` (sessions, messages, `ai.send`, `ai.stop`, `ai.status`, the
//!   autonomy commands).
//! - [`words`]: sentences for the person, in the seven languages.

pub mod ask;
pub mod brief;
pub mod catalogue;
pub mod chat;
pub mod cut;
pub mod egress;
pub mod llm;
pub mod module;
pub mod places;
pub mod provider;
mod recommendations;
pub mod settings;
pub mod stop;
mod time_review;
pub mod turn;
pub mod vault;
pub mod words;

pub use llm::{Allowance, AnthropicLlm, FakeLlm, Llm, LlmError, LlmReply, LlmRequest};
pub use module::{Agent, module, register};
pub use settings::Config;
pub use turn::{Caps, NewMessage, RecordError, Status, TurnInput, run_turn};

#[cfg(test)]
mod tests;
