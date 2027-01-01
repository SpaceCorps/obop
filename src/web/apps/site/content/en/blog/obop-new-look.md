---
title: "obop has a new look: what we changed in two days"
description: "We redesigned obop on 30 and 31 December. See how a trial now starts from your industry and what you can change in your own workspace."
screenshot: "/blog/obop-new-look/expenses-filter.png"
date: "2027-01-01"
author: "obop"
---

A teacher walks into your bookshop on Monday and asks for twelve copies of a novel by Friday. Which apps do you need to check the shelves, order the missing copies and ring up the sale? With obop’s new look, you can follow a book order on the website, start a trial with the right apps and adjust the workspace to suit you.

<figure>
<video controls playsinline preload="none" poster="/blog/obop-new-look/poster.jpg" width="1152" height="648" style="max-width:100%;height:auto">
<source src="/blog/obop-new-look/obop-new-look.mp4" type="video/mp4">
<track kind="captions" src="/blog/obop-new-look/obop-new-look.vtt" srclang="en" label="English">
</video>
<figcaption><a href="/blog/obop-new-look/obop-new-look.mp4">Watch the redesign in 35 seconds</a>. Compare the old and new screens with English narration and captions.</figcaption>
</figure>

## What can you see before you sign up?

On 30 December 2026 we started with the [homepage](/). By the end of the next day we’d carried the same look into the workspace. On the homepage, pick Inventory in the [app browser](/#apps) and enlarge the stock list. Look for the two rows labelled Laptop. They show why it helps to see the product before you sign up.

<figure>
<a href="/blog/obop-new-look/inventory.png" target="_blank" rel="noopener"><img src="/blog/obop-new-look/inventory.png" alt="Screenshot of the locally built obop homepage showing the Inventory preview with sample stock split by location." width="1112" height="542" style="max-width:100%;height:auto"></a>
<figcaption>The same product appears twice. There are 88 laptops in the stockroom and 39 in the main store.</figcaption>
</figure>

Sometimes the question is what happens when you finish in one app and move to the next. Further down the page, [follow a lead through to an invoice](/#platform). A customer asks about a warehouse pilot. You enter the enquiry in [CRM](/blog/crm-pipeline-leads/) and use the same contact when you [write the quote in Sales](/blog/sales-quotations-to-orders/). Once the customer accepts, you confirm the order and create a draft invoice. A person still checks the amount before posting it.

We carried that idea through to the [blog](/blog/). A drawing of a chart could tell you a post was about dashboards. Now the card for [Dashboards](/blog/dashboards-in-obop/) shows the sales figures and charts you’ll find in the article. The same menu stays at the top as you move between the blog, the apps and the documentation.

## How does a bookshop get the right apps?

The [industry directory](https://obop.dev/industries/) covers 104 kinds of business, from bakeries to law firms. You can search by business or by app. Each page follows a working day in three steps, with a screenshot you can open at full size for each one.

Take the [Book Store example](https://obop.dev/industries/book-store/). The teacher needs twelve books. Suppose you have four on the shop floor and three in the stockroom. Here’s how to work out what you can promise.

1. **Count the copies in [Inventory](/blog/inventory-and-stock-moves-in-obop/).** Check both locations. If you only count the four on the shelf, you’ll order three more than you need.
2. **Order five in [Purchase](/blog/purchase-orders-in-obop/).** When the box arrives, compare what’s inside with the order. If you set a receiving location, check and validate the stock moves before counting the new copies as available.
3. **Sell the set in [Point of Sale](/blog/point-of-sale-in-obop/).** Put all twelve on one receipt. Keep the receipt number so the colleague working on Saturday can find the sale if someone brings a book back.

The distinction between stock and equipment matters here. The books are stock you intend to sell. The scanner you lend to a colleague belongs in the [equipment register](/blog/obop-equipment-register/). That’s why you’ll see Equipment and HR in setup alongside the three apps for the shop.

## What happens when you start a trial?

Choose **Start free trial** on the book store page. When you reach **New instance**, check the line above the name field. It should say **Book Store trial** and list the apps. If you meant to try another business, choose **Change industry** before you start. We’ve called our example shop Willow Books.

<figure>
<a href="/blog/obop-new-look/trial-industry.png" target="_blank" rel="noopener"><img src="/blog/obop-new-look/trial-industry.png" alt="Screenshot from the video showing the Book Store trial, its five listed apps and the sample name Willow Books." width="1008" height="792" style="max-width:100%;height:auto"></a>
<figcaption>Willow Books is a made-up name. The three shop apps come from the industry you chose. HR and Equipment come with every instance.</figcaption>
</figure>

The website and the trial use the [same list of industries and apps](https://github.com/SpaceCorps/obop/blob/main/src/packages/industries.json). obop installs the selected apps before you open your workspace. The story gives you a task to try. You can make up your own titles, quantities and supplier names as you go.

The trial lasts **14 days** and asks for no payment details. When it ends, we delete the instance and everything in it. Use sample data throughout and keep real customer details out of the trial. The trial does not include the AI agent.

## Why does the Expenses list show €803?

Look at the eight claims below. If you’re about to reimburse people, the total at the bottom looks like a useful figure. But the €106 for materials is still a draft, and the €138 for fuel is waiting for approval. How much is ready to pay?

<figure>
<a href="/blog/obop-new-look/expenses-filter.png" target="_blank" rel="noopener"><img src="/blog/obop-new-look/expenses-filter.png" alt="Screenshot of Expenses from the video with Not refused selected in charcoal and eight sample claims totalling €803." width="1146" height="694" style="max-width:100%;height:auto"></a>
<figcaption>Look for the dark bar on the left. The same filter appears above the list, beside the search icon.</figcaption>
</figure>

**Not refused** is the [default Expenses filter](https://github.com/SpaceCorps/obop/blob/main/src/packages/expenses.toml). It leaves drafts, submitted claims, approved claims and even paid claims in view. Switch to **To pay** to see just the approved ones. In this example that leaves €74 for parking and €170 for lunch. The answer is **€244**.

That’s why we wanted the active filter to stand out. In a new workspace the default accent has changed from violet to neutral grey. We’ve also reworked the navigation and set the text in Albert Sans, the typeface we use on the website.

You can try the same exercise on your own instance. If you run obop yourself and don’t have [Expenses](/blog/expense-claims-in-obop/) installed, the [command line](/docs/reference/cli/) lets you add it from the catalogue.

```bash
obop modules install-from expenses
```

## How do you make the workspace your own?

Open **Customize** and choose **Theme**. You can keep Neutral, pick the green of obop.dev or open **Theme presets** for 35 choices adapted from [daisyUI](https://daisyui.com/docs/themes/). Try the **business** preset for a compact list. If you like the colours but find the rows too close together, keep the theme and move **Density** towards Relaxed.

<figure>
<a href="/blog/obop-new-look/themes.png" target="_blank" rel="noopener"><img src="/blog/obop-new-look/themes.png" alt="Illustration from the video of accent colours and the Density and Corners sliders beside four sample expenses." width="1144" height="420" style="max-width:100%;height:auto"></a>
<figcaption>The video simplifies the Customize screen so you can watch the spacing and corners change on the same four rows.</figcaption>
</figure>

Both sliders have five steps. **Density** runs from Compact to Sparse. **Corners** runs from Sharp to Round. Choosing a preset moves both sliders to its [starting values](https://github.com/SpaceCorps/obop/blob/main/src/web/packages/ui/src/palettes.ts). Choose the colours first, then adjust the sliders. That way a second preset won’t undo the spacing you just picked.

If you already chose an accent, the new default leaves it alone. We also keep the default your administrator set. Your [personal choices](https://github.com/SpaceCorps/obop/blob/main/src/web/apps/backoffice/src/theme.ts) stay in the browser you used. On a shared computer, check which browser profile you’re using. **Reset mine** takes you back to the settings for the instance. Administrators can use **Set for everyone** to change that starting point for the team.

## What’s still unfinished?

obop is [below version 1.0](/roadmap/). The industry stories are in English for now. We plan to offer [hosting](/pricing/) for ongoing use. Today, if you want to keep working with your own records, you’ll need to [run obop on your own server](/docs/getting-started/).

Two days is a short time to change this many screens. If a button disappears or a label gets cut off, [open an issue on GitHub](https://github.com/SpaceCorps/obop/issues). Tell us which app you were in, which theme you chose and whether you were on a phone or a computer. If you include a screenshot, use sample records.

## What to read next

- [How the obop design system works](/blog/obop-design-system-and-ui-rules/)
- [How to put your name and logo on an instance](/blog/obop-instance-branding/)
- [The original SpaceCorps introduction to obop](https://spacecorps.tech/blog/obop.html) and its [25-second video of the earlier interface](https://spacecorps.tech/blog/media/obop-teaser.mp4)
- [The obop repository on GitHub](https://github.com/SpaceCorps/obop)
