---
title: "Hosted obop with an AI allowance: the plans we plan (not offered yet)"
description: "A proposal for hosted obop in three plans with a monthly AI allowance through SpaceCorps' own proxy: what the code does, what is proposed, what never ran for real."
date: "2026-12-20"
author: "obop"
---

Hosted obop with an AI allowance is a plan, not a product. SpaceCorps does not host obop for other people today, no plan is offered, nothing is charged, and the prices in this post are not final: they are proposals in decision D110, which the owner has not ratified. The code for the plans, the sign-up flow and the allowance is in [pull request 306](https://github.com/SpaceCorps/obop/pull/306), open and not on main, and none of it has run against a real Stripe account, a real proxy or a real model. We write about it now because the proposal is concrete enough to read, and because it would change what this site says about hosting. It is the third of three posts, after [the agent](/blog/the-ai-agent-inside-obop/) and [its autonomy slider](/blog/agent-autonomy-levels-in-obop/).

## What does the site say today, and what would change?

The [pricing page](/pricing/) says "Free to use. Hosting planned." and shows planned prices for dedicated servers, from the owner's ruling OR-22. The [roadmap](/roadmap/) says that SpaceCorps does not host obop for other people yet and that nothing is charged. The rulings OR-22 and OR-40 are in the [decision register](https://github.com/SpaceCorps/obop/blob/main/docs/DECISIONS.md), and OR-40 of 11 November says the hosted beta is not live. D110 proposes something more for the hosted service only: three plans, each with an AI allowance. Because OR-22 names dedicated servers as the one planned paid service, the owner has to rule before any of it can go live. The software stays [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) and free, and the proposal keeps it that way: every plan has every module. The shorthand in the proposal is that obop is an AI-native Shopify or Odoo: one business on one data model, run together with an agent that can use the commands of every module its person may use.

## Which plans are proposed?

Prices are in euro per month, excluding VAT, and end in 9 like the dedicated-server prices. The AI cap is in US dollars per 30 days, and the rate limit is in requests per minute. Every plan has every module: plans differ only in the allowance, the models, the instance count and the rate limit.

| Plan     | EUR/month | Instances | AI cap, USD | About tokens | Models              | Requests/min |
| -------- | --------- | --------- | ----------- | ------------ | ------------------- | ------------ |
| Solo     | 19        | 1         | 4           | 20 M         | Haiku               | 30           |
| Team     | 49        | 1         | 12          | 65 M         | Haiku, Sonnet       | 60           |
| Business | 129       | 3         | 35          | 190 M        | Haiku, Sonnet, Opus | 120          |

The token figure is not metered. The proxy counts dollars, and the control plane turns the cap into "about N tokens" at one assumed blended price for the plan's default model, so a stronger model uses the allowance faster. The instance cap of an account is the largest count among the plans it holds, and every instance has a subscription and a key of its own. The table therefore does not say what an account with three instances would pay; that is a question for the owner. This is the answer of the control plane's public plan list on a local run, wrapped for reading and cut after the first plan:

```bash
curl -s http://127.0.0.1:8090/api/platform/plans
# {"plans":[{"ai_cap_usd":4,"approx_tokens":20000000,"currency":"EUR",
#   "id":"solo","instances":1,"interval":"month","models":["claude-haiku-5-5"],
#   "name":"Solo","price_eur":19,"rpm":30}, ...]}
```

<figure style="margin:1.5rem 0">
<img src="/blog/hosted-obop-with-an-ai-allowance-planned/signup-plan-picker.png" alt="Screenshot of the new-instance form of the sign-up app on a local build: three plan cards Solo, Team and Business with euro prices and AI allowances, a name field, the agent slider and the button Pay and create." width="880" height="664" loading="lazy" style="max-width:100%;height:auto">
<figcaption>A real screenshot of the sign-up app of the pull request, run locally with the fake provisioner, with no Stripe and no proxy. Nothing was charged.</figcaption>
</figure>

## How would the allowance work?

SpaceCorps would run a [LiteLLM](https://docs.litellm.ai/docs/proxy/virtual_keys) proxy, and the control plane would make one virtual key per instance. LiteLLM's virtual keys carry a budget, a budget period and rate limits. The control plane asks for a key named after the instance, limited to the plan's models, with a budget in dollars for 30 days, the plan's requests per minute and 4 requests at a time. The key's metadata holds the instance, the plan and a hash of the owner, no email and no name. The instance receives the proxy's address, its own key and the plan's default model as environment settings; the proxy's master key stays with the control plane and is never given to an instance. A plan change updates the key, a cancelled subscription blocks it, a paid invoice unblocks it again, and deleting the instance deletes it. A call that fails is remembered and retried every five minutes. If the proxy refuses to make the key while an instance is being set up, provisioning fails with a reason, so an instance does not start without the AI its plan lists.

Anyone who runs obop themselves uses the same settings with any endpoint that speaks the Messages shape and their own key. There is no plan, no allowance and no budget in that case, and `OBOP_AI=off` turns the assistant off.

<figure style="margin:1.5rem 0">
<img src="/blog/hosted-obop-with-an-ai-allowance-planned/diagram-signup-to-allowance.png" alt="Diagram, not a screenshot: the sign-up app asks the control plane for an instance, Stripe Checkout in test mode and a signed webhook confirm payment, the proxy makes one key per instance, and the instance's agent calls the proxy." width="1100" height="368" loading="lazy" style="max-width:100%;height:auto">
<figcaption>A diagram, not a screenshot. Every box is planned or built only against local stand-ins.</figcaption>
</figure>

## How would paying and provisioning work?

The sign-up app asks for a plan, a name and the agent's level. With Stripe configured, the control plane records the instance as awaiting payment and opens a [Stripe Checkout](https://docs.stripe.com/payments/checkout) session in subscription mode. It sends the price, the instance id, the plan and the return addresses, and no email or name. A signed [webhook](https://docs.stripe.com/webhooks) then moves the instance on: a paid checkout or invoice starts provisioning, a failed invoice marks it past due, and a deleted subscription suspends it and blocks its key; a later paid invoice brings it back. A replayed event is ignored. Each instance also gets a link to Stripe's billing portal, and a plan can be changed through the control plane or the portal. The deployment notes say to use Stripe's test mode only until the owner says otherwise, and Stripe's [testing guide](https://docs.stripe.com/testing) lists the test cards. Without the Stripe settings the control plane creates instances at once, free, and says so loudly in its log; that mode is for local development. Stripe's [subscriptions overview](https://docs.stripe.com/billing/subscriptions/overview) explains the vocabulary.

## What happens when the allowance is used?

When the proxy refuses a turn because the budget is spent, obop recognises the budget error and answers the person with a notice: "This month's AI allowance is used". The notice says that the chats can still be read, which holds for the commands; the panel's history list has the flaw described in the [first post](/blog/the-ai-agent-inside-obop/). Everything in obop other than the assistant keeps working. The assistant answers again when the key's budget period starts over. We saw this on a local build with the scripted stand-in answering with a budget error, which tests obop's wording and not the proxy. No top-up or overage exists in the code. The sign-up app has a bar for the allowance, "X of about Y AI tokens used this month", fed from the proxy's key information; the back office has a meter that its status command does not feed yet, so nothing shows there.

<figure style="margin:1.5rem 0">
<img src="/blog/hosted-obop-with-an-ai-allowance-planned/ai-panel-allowance-used.png" alt="Screenshot of the AI assistant panel on a local build: a warning that this month's AI allowance is used, the note that chats can still be read, and the composer still holding the unsent text." width="1100" height="720" loading="lazy" style="max-width:100%;height:auto">
<figcaption>A real screenshot of the notice. The budget error was produced by a scripted stand-in, not by a proxy.</figcaption>
</figure>

## What is missing, undecided or unverified?

The pull request lists what it did not check: any real Stripe, proxy or model call, the checkout redirect, billing portal and allowance meter in a browser, the PostgreSQL path of the agent, and the pricing page in a browser. Its known gaps are that a suspension changes the status and the key but does not stop the service, that unpaid instances never expire, and that a plan change does not update the model list of a running instance. The sign-up app says of a suspended instance that its data is kept for 30 days, but no code deletes it. Still to be decided, per D110 and the pull request: the prices and caps, VAT, the terms and data processing agreement for hosted users and for the prompts that pass through the proxy to Anthropic, the upper limit that the SpaceCorps proxy puts on a key (20 dollars and 120 requests per minute today, against the 35 dollars Business asks for), and whether the free hosted sandbox gets the assistant. Invoices from obop itself, abuse screening and live Stripe keys are not built. Our local runs used a debug build from a few commits before the branch tip, with the sign-up app built from the branch tip.

## Does the free, self-hosted path stay complete?

That is the rule of the proposal, and the plans are written against it. Nothing is held back from a self-hosted instance: the agent, the levels and the approvals are the same code, and the allowance is only a way of paying for a model. The [self-hosting guide](/docs/reference/self-hosting/) and the [pricing page](/pricing/) describe the free path as it is today. If you want an outside view of the proxy part, here is a third-party video: [LiteLLM Proxy Tutorial: Track Costs, Budgets, and Multi-Provider LLM Usage](https://www.youtube.com/watch?v=9t-W51EHgzY) by Ready Tensor. It is about LiteLLM in general, not about obop or its plans.

## What to read next

Read [what obop is and is not yet](/blog/what-obop-is-and-is-not-yet/) for the wider state, the [platform page](/platform/) for the control plane and the [instances concept](/docs/concepts/instances/) for what an instance is. For the agent that the allowance pays for, start with [The AI agent inside obop](/blog/the-ai-agent-inside-obop/).
