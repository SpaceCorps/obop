---
title: "Privacy"
description: "Draft privacy notice for the obop website and for the free trial SpaceCorps runs at obop.dev: what is collected, why, how long, and your rights. Paid hosting is planned and not offered yet. A draft for review by counsel, not legal advice."
lead: "A plain-language draft of how this website and the free trial at obop.dev handle personal data. Paid hosting is planned and not offered yet."
eyebrow: "Draft"
---

> **This is a draft.** It describes in plain language part of what the software does today; it is not complete. It is not legal advice and is not a final, reviewed notice. It will be replaced after review by counsel. Do not rely on it as a contract.

## Who is responsible

The obop project, run by SpaceCorps. There is no data protection officer or EU representative named yet; those details will be added in the final notice.

## This website

- The pages of this website set **no cookies** and use no analytics, advertising or third-party scripts, fonts or images. All fonts and scripts are served from this site.
- Your chosen colour theme and the dismissal of the language hint are stored in your own browser (local storage). They never leave your device.
- Like any web server, the server that hosts this site processes your IP address and the pages you request to deliver them. We do not use that to build profiles.
- The control plane software that serves these pages can also serve a sign-up app at `/app/`, a forum at `/community` and a status page at `/status`. At obop.dev it serves the sign-up app; the forum and the status page are switched off. The sentences above are about the pages of the site only.
- The sign-up app sets a cookie for your language (one year) when it opens without a language you chose earlier and without `?lang=` in the address, and again when you choose a language. It also remembers a language you choose in your browser's local storage, and keeps your sign-in token in your browser's session storage until you sign out or close the tab. If you choose **Continue with Google**, it sets cookies whose names begin with `obop_google_`, so that only the browser that began the sign-in can finish it: one that ends after ten minutes and one that ends after one minute. The page loads nothing from Google; your browser goes to Google only when you choose that button.
- The forum sets a cookie for your language (one year) when you ask for a language with `?lang=`, a cookie for form protection (four hours) when you open its sign-in or sign-up form while signed out and, when you sign in or sign up, a cookie for your session (30 days). A forum account is a control plane account; its display name and posts are public. Its full email address is not shown, but if you have not chosen a display name the forum makes one from the part of your email before the @. The status page lists, by name, instances that do not respond.

## The free trial

SpaceCorps runs a free trial of obop at obop.dev. When you create an account in the sign-up app and start a trial instance, the control plane software processes at least the following:

| Data                                    | Why                                                                                        | Where                                                     |
| --------------------------------------- | ------------------------------------------------------------------------------------------ | --------------------------------------------------------- |
| Email address                           | Sign in, and to identify the account                                                       | The control plane and, as your admin login, your instance |
| Password                                | Sign in. Stored only as a one-way Argon2id hash                                            | The control plane and your instance, both as a hash       |
| Google account id                       | Only if you continue with Google: to know your account again                               | The control plane                                         |
| Instance name and address               | To provision and show your instance                                                        | The control plane                                         |
| When the trial started and ends         | To end the trial and delete the instance                                                   | The control plane                                         |
| Your network address                    | To limit sign-ups and sign-ins with Google. Kept only as a keyed hash, for an hour at most | The control plane                                         |
| Everything you enter into your instance | To run the instance                                                                        | A database belonging to your instance                     |

**Continue with Google.** If you choose it, Google signs you in and tells us your Google account id, your email address and whether Google has confirmed that address. We ask for nothing else: not your name, your picture or your contacts. Your account here then has no password. You choose one for your instance when you create it, and the control plane keeps its hash only until the instance is set up. Google processes the sign-in under its own privacy policy.

The control plane also keeps a log of account events, such as a sign-in with Google or a refused attempt. An entry of your account has your email address in it.

The trial is for trying obop: do not enter real personal data of other people into it (see the [Terms](/terms/)). We do not sell personal data, and the trial needs no payment card, so none is collected. Trial instances have no AI assistant, so nothing you enter is sent to an AI model.

## Subprocessors

The free trial runs on Sliplane servers. The places data is processed and the list of subprocessors will be set out in the final notice and in a data processing agreement, which do not exist yet.

## How long

When the trial ends, the control plane deletes the instance and drops its database, with everything you entered in it. It keeps its own record of the instance (owner email, name, address, dates), marked deleted, until you delete your account. The account (email address, password hash or Google account id) is also kept until you delete it. An entry in the log about a sign-in with Google is deleted after a year; the other entries of your account are kept as long as the account is.

**Deleting your account.** In the sign-up app choose **Security** and then **Delete account**, or ask us through the [Contact](/contact/) page. This deletes your instances with their databases, your account (email address, password hash, second factor, passkeys, sessions and the link to a Google account) and the log entries about your account, and it clears your email address and the names and web addresses of your instances from our records of them. What stays does not name you: a record that an instance existed (its plan, its dates and whether it was set up), log entries about that instance that point to the record only, and one line that an account was deleted. A keyed hash that counts the trials started in a day ends within a day.

Backups are not edited. Backups of our databases hold your data until they are replaced, and restoring an old one can bring a deleted account back. Backups an instance wrote are not removed.

## Your rights

Depending on where you live you may have rights to access, correct, delete, restrict or move your data and to object to processing. Until a mailbox exists, open a request through the channels on the [Contact](/contact/) page without including personal data, and we will arrange a private way to continue.

## Children

obop is not intended for children.

## Changes

This draft will change. The final notice will carry a date.
