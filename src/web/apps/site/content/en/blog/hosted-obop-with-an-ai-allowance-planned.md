---
title: "Hosted obop with an AI allowance: the plans we plan (not offered yet)"
description: "A proposal for hosted obop in three plans with a monthly AI allowance through SpaceCorps' own proxy: what the code does, what is proposed, what never ran for real."
date: "2026-12-20"
author: "obop"
---

Hosted obop with an AI allowance is a plan, not a product. SpaceCorps does not host obop for other people today, no plan is offered, nothing is charged, and the prices in this post are not final: they are proposals in decision D110, which the owner has not ratified. The code for the plans, the sign-up flow and the allowance is in [pull request 306](https://github.com/SpaceCorps/obop/pull/306) and the review fixes that followed it, and none of it has run against a real Stripe account, a real proxy or a real model. We write about it now because the proposal is concrete enough to read, and because this site's pricing page already shows the plans, as planned and not offered. It is the third of three posts, after [the agent](/blog/the-ai-agent-inside-obop/) and [its autonomy slider](/blog/agent-autonomy-levels-in-obop/).

## What does the site say today, and what would change?

The home page teaser reads "Free to use. Hosting planned." The [pricing page](/pricing/) shows planned prices for dedicated servers, from the owner's ruling OR-22, and since pull request 306 also a block with the three plans of D110, in English only. Both are marked as not offered and not charged. The [roadmap](/roadmap/) says that SpaceCorps does not host obop for other people yet and that nothing is charged. The rulings OR-22 and OR-40 are in the [decision register](https://github.com/SpaceCorps/obop/blob/main/docs/DECISIONS.md), and OR-40 of 11 November says the hosted beta is not live. D110 proposes something more for the hosted service only: three plans, each with an AI allowance. The owner has not ruled on those plans or their prices. Because OR-22 names dedicated servers as the one planned paid service, the owner has to rule before any of it can go live. The software stays [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) and free, and the proposal keeps it that way: every plan has every module. The shorthand in the proposal is that obop is an AI-native Shopify or Odoo: one business on one data model, run together with an agent that can use the commands of every module its person may use.

## Which plans are proposed?

Prices are in euro per month, excluding VAT, and end in 9 like the dedicated-server prices. The AI cap is in US dollars per 30 days, and the rate limit is in requests per minute. Every plan has every module: plans differ only in the allowance, the models, the instance count and the rate limit.

| Plan     | EUR/month | Instances | AI cap, USD | About tokens | Models on the key   | Requests/min |
| -------- | --------- | --------- | ----------- | ------------ | ------------------- | ------------ |
| Solo     | 19        | 1         | 4           | 20 M         | Haiku               | 30           |
| Team     | 49        | 1         | 12          | 65 M         | Haiku, Sonnet       | 60           |
| Business | 129       | 3         | 35          | 190 M        | Haiku, Sonnet, Opus | 120          |

The models column lists what the plan's key may call. An instance starts with the first model of its plan, which is Haiku on all three plans.

The token figure is not metered. The proxy counts dollars, and the table shows the dollar cap as "about N tokens" at one assumed blended price of Haiku, 18 US cents per million tokens for a mix of four parts input to one part output, rounded down. Where a screen shows tokens used, it turns the key's spend into tokens in the same way. The figure is therefore an estimate and can be well off: it depends on the model and on the mix of input and output, and a stronger model uses the allowance faster. The dollar cap is what the proxy enforces.

Business allows up to three instances on one account. Each instance is its own subscription at the price of its own plan, with a key of its own, so the 129 euros of the Business row is the price of one instance, and the table does not price three. The control plane takes the largest instance count among the plans an account holds, the new one included. All of this is a proposal.

This is the shape of the answer of the control plane's public plan list, as the code builds it, wrapped for reading and cut after the first plan. `billing` says whether Stripe is set up. We did not run the control plane for this post.

```bash
curl -s http://127.0.0.1:8090/api/platform/plans
# {"billing":false,"plans":[{"ai_cap_usd":4,"approx_tokens":20000000,
#   "currency":"EUR","id":"solo","instances":1,"interval":"month",
#   "models":["claude-haiku-5-5"],"name":"Solo","price_eur":19,"rpm":30}, ...]}
```

The sign-up app shows the plans as three cards with the price, the instance count, the allowance and the models, then a name field, the agent slider and a button. The button reads "Create", or "Pay and create" when that answer says Stripe is set up. We have no current screenshot of the form.

## How would the allowance work?

SpaceCorps would run a [LiteLLM](https://docs.litellm.ai/docs/proxy/virtual_keys) proxy, and the control plane would make one virtual key per instance. LiteLLM's virtual keys carry a budget, a budget period and rate limits. The control plane asks for a key named after the instance, limited to the plan's models, with a budget in dollars for 30 days, the plan's requests per minute and 4 requests at a time. The key's metadata holds the instance, the plan and a reference to the owner, no email and no name. The reference is a keyed hash, made under a secret that stays in the control plane's database, so nobody who only holds the proxy's list of keys can work it out from an email address, and it still says "the same owner again". The instance receives the proxy's address, its own key and the plan's models, with the first of them as its default, as environment settings; the proxy's master key stays with the control plane and is never given to an instance. A plan change updates the key, a cancelled subscription blocks it, a paid invoice unblocks it again, and deleting the instance deletes it. A key change that the proxy refuses is remembered and retried every five minutes. A key that the proxy refuses to make while an instance is being set up is a failed attempt like any other: the set-up is tried again, and the instance does not start without the AI its plan lists.

What the proxy and the model provider see is the traffic of the assistant: what you type and what the tools return, with the fields marked as personal data masked, as the [first post](/blog/the-ai-agent-inside-obop/) says. The system prompt does not name the person or the business, and the request carries no user identifier. But what you type and every field that is not marked as personal data are not masked, so they pass through the proxy to the model provider. A hosted customer's data processing agreement would have to name that flow. There is none yet.

Anyone who runs obop themselves uses the same settings with any endpoint that speaks the Messages shape and their own key. There is no plan, no allowance and no budget in that case, and `OBOP_AI=off` turns the assistant off.

<figure style="margin:1.5rem 0">
<img src="/blog/hosted-obop-with-an-ai-allowance-planned/diagram-signup-to-allowance.png" alt="Diagram, not a screenshot: the sign-up app asks the control plane for an instance, Stripe Checkout in test mode and a signed webhook confirm payment, the proxy makes one key per instance, and the instance's agent calls the proxy." width="1100" height="368" loading="lazy" style="max-width:100%;height:auto">
<figcaption>A diagram, not a screenshot. Every box is planned or built only against local stand-ins.</figcaption>
</figure>

## How would paying and provisioning work?

The sign-up app asks for a plan, a name and the agent's level. With Stripe configured, the control plane records the instance as awaiting payment and opens a [Stripe Checkout](https://docs.stripe.com/payments/checkout) session in subscription mode. It sends the price, the instance id, the plan and the return addresses, and no email or name. A signed [webhook](https://docs.stripe.com/webhooks) then moves the instance on: a paid checkout or invoice starts provisioning, a failed invoice marks it past due, and a deleted subscription suspends it and blocks its key; a later paid invoice brings it back. A replayed event is ignored. An instance that waited 48 hours for its payment is marked deleted and gives its name back. If setting up a paid instance fails, it is tried again, up to six times in all. After the sixth failure the subscription is cancelled and the instance is flagged for a refund. The control plane never refunds by itself: the operator refunds the first payment by hand in Stripe's Dashboard. Sign-up accepts five attempts an hour from one client address.

Each instance also gets a link to Stripe's billing portal, for the payment method, the invoices and cancelling. A plan change does not go through the portal. The operator is told to leave the portal's plan switch off, because a switch there would move the key's allowance whether or not the difference was paid. The control plane has its own plan change, a call of its API, and the sign-up app has no control for it today. It is refused unless the instance is running, it invoices a dearer plan at once, it fails the whole change when that payment does not go through, and it moves the key only after Stripe has confirmed the new price. The deployment notes say to use Stripe's test mode only until the owner says otherwise, and in test mode an instance's key is capped at 50 US cents per 30 days, because anyone can pay with a published test card. Stripe's [testing guide](https://docs.stripe.com/testing) lists the test cards. Without the Stripe settings the control plane creates instances at once, free, and says so loudly in its log; that mode is for local development, and a control plane that has the proxy set but not Stripe refuses to start on any address but loopback unless an operator says that is meant. Stripe's [subscriptions overview](https://docs.stripe.com/billing/subscriptions/overview) explains the vocabulary.

## What happens when the allowance is used?

When the proxy refuses a turn because the key's budget is spent, obop recognises the budget error by what its body says, at whatever status the proxy answers with, and tells the person that the allowance is used. LiteLLM answers a spent budget with status 422 by default in its newer versions and with 429 or 400 in older ones. Chats can still be read, in the commands and in the panel's history list, and everything in obop other than the assistant keeps working. The assistant answers again when the key's budget period starts over. The limits of the model provider behind the proxy are not the customer's allowance and are not reported as one: a spend cap on the provider's account, an empty credit balance or the provider's rate limits answer that the AI service is unavailable. We saw the allowance notice on a local build with the scripted stand-in answering with a budget error, which tests obop's wording and not the proxy. No top-up or overage exists in the code. The sign-up app has a bar for the allowance, fed from the proxy's key information.

<figure style="margin:1.5rem 0">
<img src="/blog/hosted-obop-with-an-ai-allowance-planned/ai-panel-allowance-used.png" alt="Screenshot of the AI assistant panel on a local build: a warning that this month's AI allowance is used, the note that chats can still be read, and the composer still holding the unsent text." width="1100" height="720" loading="lazy" style="max-width:100%;height:auto">
<figcaption>A real screenshot of the notice, from the build of the pull request. The budget error was produced by a scripted stand-in, not by a proxy. The words on the panel, the notice and the welcome text above it included, are not final.</figcaption>
</figure>

## What is missing, undecided or unverified?

The pull request lists what it did not check: any real Stripe, proxy or model call, the checkout redirect, billing portal and allowance meter in a browser, the PostgreSQL path of the agent, and the pricing page in a browser. Its known gaps were that a suspension changes the status and the key but does not stop the service, that unpaid instances never expire, and that a plan change does not update the model list of a running instance. Unpaid instances now expire after 48 hours, and a plan change is refused unless the instance is running. The other two gaps remain: the service of a suspended instance keeps running, and an instance reads its model settings at start, so a plan change that alters the models reaches the proxy's key and not a running instance. How long the data of a suspended instance is kept is not decided. No code deletes it, and the 30 days that the sign-up app's text has named are not backed by anything. Still to be decided, per D110 and the pull request: the prices and caps, VAT, the terms and data processing agreement for hosted users and for the prompts that pass through the proxy to Anthropic, the upper limit that the SpaceCorps proxy puts on a key (20 dollars and 120 requests per minute today, against the 35 dollars Business asks for), and whether the free hosted sandbox gets the assistant. Invoices from obop itself, abuse screening beyond the sign-up limit and live Stripe keys are not built. Our local runs used a debug build from a few commits before the branch tip, with the sign-up app built from the branch tip.

## Does the free, self-hosted path stay complete?

That is the rule of the proposal, and the plans are written against it. Nothing is held back from a self-hosted instance: the agent, the levels and the approvals are the same code, and the allowance is only a way of paying for a model. The [self-hosting guide](/docs/reference/self-hosting/) and the [pricing page](/pricing/) describe the free path as it is today. If you want an outside view of the proxy part, here is a third-party video: [LiteLLM Proxy Tutorial: Track Costs, Budgets, and Multi-Provider LLM Usage](https://www.youtube.com/watch?v=9t-W51EHgzY) by Ready Tensor. It is about LiteLLM in general, not about obop or its plans.

## What to read next

Read [what obop is and is not yet](/blog/what-obop-is-and-is-not-yet/) for the wider state, the [platform page](/platform/) for the control plane and the [instances concept](/docs/concepts/instances/) for what an instance is. For the agent that the allowance pays for, start with [The AI agent inside obop](/blog/the-ai-agent-inside-obop/).
