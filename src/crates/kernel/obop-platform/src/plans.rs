//! The hosted plans (D110, `docs/spec/hosted-ai.md` section 1): one table, mirrored by
//! `web/apps/site/data/plans.ts`. Every plan has every module; plans differ only in the AI
//! allowance, the models the key may call, the instance count and the rate limit (OR-2).

use serde_json::{Value as J, json};

/// One hosted plan. Prices are EUR per month, excluding VAT; the AI cap is enforced as a USD
/// budget on the instance's key in the llmproxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    pub id: &'static str,
    pub name: &'static str,
    pub price_eur: u32,
    /// How many instances an account on this plan may hold.
    pub instances: usize,
    /// The AI allowance, in USD a month (`BUDGET_DURATION`).
    pub ai_cap_usd: u32,
    /// The cap in millions of tokens at the blended price of the default model.
    pub approx_tokens_m: u32,
    /// The proxy's model names the key may call; the first is the default.
    pub models: &'static [&'static str],
    pub rpm: u32,
}

/// The `plan` of an instance that nobody pays for: the free trial (`crate::trial`). It is not a
/// row of [`PLANS`]: it has no price, no AI allowance and no subscription, and it ends.
pub const TRIAL: &str = "trial";

/// What the proxy is asked for. LiteLLM does not count 30 days: such a budget starts again on the
/// first of each month at 00:00 UTC, so people are told "a month" (docs/DEPLOY.md, "The month of
/// the allowance").
pub const BUDGET_DURATION: &str = "30d";
/// The blended price of the default model (Haiku 5.5, 4:1 in:out), USD per million tokens, in
/// cents, to turn spend into the "about N tokens" the person sees.
pub const BLENDED_CENTS_PER_MTOK: u64 = 18;

pub const PLANS: [Plan; 3] = [
    Plan {
        id: "solo",
        name: "Solo",
        price_eur: 19,
        instances: 1,
        ai_cap_usd: 4,
        approx_tokens_m: 20,
        models: &["claude-haiku-5-5"],
        rpm: 30,
    },
    Plan {
        id: "team",
        name: "Team",
        price_eur: 49,
        instances: 1,
        ai_cap_usd: 12,
        approx_tokens_m: 65,
        models: &["claude-haiku-5-5", "claude-sonnet-5-5"],
        rpm: 60,
    },
    Plan {
        id: "business",
        name: "Business",
        price_eur: 129,
        instances: 3,
        ai_cap_usd: 35,
        approx_tokens_m: 190,
        models: &["claude-haiku-5-5", "claude-sonnet-5-5", "claude-opus-5-5"],
        rpm: 120,
    },
];

pub fn plan(id: &str) -> Option<&'static Plan> {
    PLANS.iter().find(|p| p.id == id)
}

/// The currency of every price of the table, as Stripe writes it.
pub const CURRENCY: &str = "eur";

impl Plan {
    pub fn default_model(&self) -> &'static str {
        self.models[0]
    }

    /// The price of a month in cents.
    pub fn cents(&self) -> i64 {
        i64::from(self.price_eur) * 100
    }

    pub fn to_json(&self) -> J {
        json!({
            "id": self.id, "name": self.name, "price_eur": self.price_eur, "currency": "EUR",
            "interval": "month", "instances": self.instances, "ai_cap_usd": self.ai_cap_usd,
            "approx_tokens": u64::from(self.approx_tokens_m) * 1_000_000,
            "models": self.models, "rpm": self.rpm,
        })
    }
}

pub fn plans_json() -> J {
    json!({"plans": PLANS.iter().map(Plan::to_json).collect::<Vec<_>>()})
}

/// The tokens a USD spend stands for at the blended price of the default model.
pub fn approx_tokens(spend_usd: f64) -> u64 {
    (spend_usd.max(0.0) * 100.0 / BLENDED_CENTS_PER_MTOK as f64 * 1_000_000.0) as u64
}

/// How much the agent does on its own (spec section 4): 0 read only, 1 read and draft,
/// 2 assistant (default), 3 full.
pub const DEFAULT_AUTONOMY: u8 = 2;

/// A level from a number (`2`, `"2"`) or a stop's name (`read_only`, `draft`, `assistant`,
/// `full`).
pub fn parse_autonomy(v: &J) -> Option<u8> {
    match v {
        J::Null => Some(DEFAULT_AUTONOMY),
        J::Number(n) => n.as_u64().filter(|n| *n <= 3).map(|n| n as u8),
        J::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "0" | "read_only" | "read-only" => Some(0),
            "1" | "draft" | "read_and_draft" => Some(1),
            "2" | "assistant" | "" => Some(2),
            "3" | "full" => Some(3),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_is_the_spec_table() {
        let got: Vec<_> = PLANS
            .iter()
            .map(|p| (p.id, p.price_eur, p.instances, p.ai_cap_usd, p.rpm))
            .collect();
        assert_eq!(
            got,
            [
                ("solo", 19, 1, 4, 30),
                ("team", 49, 1, 12, 60),
                ("business", 129, 3, 35, 120)
            ]
        );
        assert_eq!(plan("business").unwrap().models.len(), 3);
        assert!(plan("free").is_none());
        assert!(PLANS.iter().all(|p| p.price_eur % 10 == 9));
        assert_eq!(plans_json()["plans"][1]["approx_tokens"], 65_000_000);
    }

    #[test]
    fn autonomy_words_and_numbers() {
        assert_eq!(parse_autonomy(&J::Null), Some(2));
        assert_eq!(parse_autonomy(&json!(3)), Some(3));
        assert_eq!(parse_autonomy(&json!("read_only")), Some(0));
        assert_eq!(parse_autonomy(&json!("Full")), Some(3));
        assert_eq!(parse_autonomy(&json!(4)), None);
        assert_eq!(parse_autonomy(&json!("everything")), None);
    }

    #[test]
    fn tokens_follow_the_blended_price() {
        assert_eq!(approx_tokens(0.18), 1_000_000);
        assert_eq!(approx_tokens(4.0), 22_222_222);
        assert_eq!(approx_tokens(-1.0), 0);
    }
}
