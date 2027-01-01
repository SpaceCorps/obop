---
title: "HR in obop: employee records and leave requests"
description: "HR in obop: employee records, who sees pay and health data, the leave request flow, the overlap check, what AI agents may do and what is not built."
date: "2026-12-28"
author: "obop"
---

An open-source HR module has to do two things well: keep one record for each employee, and keep the private parts of that record private. This post shows how the obop Human Resources package does both, how a leave request moves from draft to approved, and what is not there yet. All names in the screenshots are invented.

## What is in the HR package?

The package is [hr.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/hr.toml), version 0.6.0, marked beta. It is one declarative file with three models: departments, employees and leave requests. A department has a name, a head and a cost centre code. An employee has a name, job title, department, line manager, work contacts, hire date and an optional link to an obop user name.

```bash
obop modules install-from hr
```

The command installs the package and registers three groups: `hr.user`, `hr.manager` and `hr.special_reader`. The [apps and modules page](/docs/concepts/apps-and-modules/) explains how packages are installed, and the [post on writing a module manifest](/blog/writing-an-obop-module-manifest/) shows how such a file is put together.

A new employee starts as onboarding. `activate` moves the record to active, and `offboard` moves it to offboarded. No step moves it back, and the record stays.

<figure>
<img src="/blog/hr-employees-and-leave-in-obop/employees.png" alt="Real screenshot of the employee gallery in the back office on a local build with sample data: four invented people with initials, department, job title and status." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the employee gallery with invented people.</figcaption>
</figure>

The back office also draws an [organisation chart](https://en.wikipedia.org/wiki/Organizational_chart) from each person's line manager. Its code is in [OrgChart.tsx](https://github.com/SpaceCorps/obop/blob/main/src/web/apps/backoffice/src/apps/hr/OrgChart.tsx).

## Who can see pay and health data?

Every field has a data class and, where needed, a group. Work name, title and contacts are directory data. Home address, birth date, national identity number, emergency contact and contract type need `hr.manager`. So do salary and the bank account. The account must be a valid [IBAN](https://en.wikipedia.org/wiki/International_Bank_Account_Number).

A third tier holds union membership, work permit expiry and health notes. Only `hr.special_reader` reads them. European law calls several of these [special categories of personal data](https://gdpr-info.eu/art-9-gdpr/), and the short video [GDPR: What are Special Categories?](https://www.youtube.com/watch?v=b6v4f9x7N5U) by Scytale on YouTube explains the term. It is not about obop. The package's classification helps you separate access. It does not make your company compliant by itself.

A photo is optional, limited to 2 MiB, never public, and its metadata such as location is removed on upload. The [data classes page](/docs/concepts/data-classes-and-masking/) and the [permission groups page](/docs/concepts/permission-groups/) describe the mechanism.

## How does a leave request work?

A request names the employee, a type of leave (paid, unpaid, parental, study or other), a first day, a last day and a number of working days. It moves through these states:

- **request** sends a draft for approval. The last day must not be before the first, and the days must be above zero.
- **approve** and **refuse** need `hr.manager`.
- **withdraw** takes a sent request back to draft before it is decided.
- **cancel** ends approved leave that was not taken, and needs `hr.manager`.

Once sent, approved, refused or cancelled, the dates, type and day count cannot be edited or the request deleted. The reason and the sick leave note stay writable, because a certificate often arrives late. To change a sent request, withdraw it first.

<figure>
<img src="/blog/hr-employees-and-leave-in-obop/time-off.png" alt="Real screenshot of the time off list on a local build with sample data, showing four leave requests with type, first day, last day, working days and state." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the time off list, with drafts and requested leave.</figcaption>
</figure>

People see only their own requests; `hr.manager` sees all of them. The server fills in who a request belongs to from the employee's linked user name, so a caller cannot set it. When your user name is linked to one employee, a new request in the back office starts on your own record.

## Can the same days be booked twice?

No. `request` and `approve` refuse days that another requested or approved leave of the same employee already holds. Drafts, refused and cancelled requests hold nothing. The message says only that the days overlap. It gives no dates or names. The check lives in [obop-leave](https://github.com/SpaceCorps/obop/blob/main/src/crates/modules/obop-leave/src/lib.rs) and runs under the write lock, so two requests sent at once cannot both pass.

<figure>
<img src="/blog/hr-employees-and-leave-in-obop/overlap.png" alt="Real screenshot of a draft leave request on a local build with sample data, refused because its days overlap another request that is asked for or approved." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the refusal when a second request covers the same days.</figcaption>
</figure>

Over the REST API the same refusal comes back as an error:

```bash
curl -s -X POST http://127.0.0.1:8080/api/hr_leave_request/request \
  -H "Authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -d '{"id":"<request id>"}'
```

## What can an AI agent do with HR data?

An agent calls the same commands over [MCP](/docs/agents/mcp/), [REST](/docs/reference/rest-api/) or the CLI, within its token scopes. Personal data reaches it as [masking tokens](/docs/agents/masking/) such as `NAME_2`, and fields in the confidential, special category and financial classes are left out and listed as denied. See [masking personal data from agents](/blog/masking-personal-data-from-ai-agents/).

Approving, refusing and cancelling leave, and offboarding a person, are marked as approval actions. An agent that calls one gets a plan id and changes nothing until a person approves it, as the [approvals page](/docs/agents/approvals/) describes. An agent can prepare and send a request without that step, if its groups allow. Read [agent safety](/docs/agents/safety/) before you give an agent `hr.manager`.

## What does a worked example look like?

The screenshots use four invented people in two departments, Workshop and Office. Robin Example asks for five days of paid leave starting on 4 January 2027. The request is sent, and it waits under the "To approve" filter. Later, a second draft for the same person covers 6 and 7 January. Pressing Request on that draft is refused, because those days are already asked for. The draft stays as it was, so the dates can be corrected and sent again.

A manager has other quick filters on the same list: "Away today" shows approved leave that covers the current date, and "Upcoming" shows approved leave that has not started. The list opens without refused and cancelled requests. A calendar colours each request by its state, and a report adds up days by employee and type of leave. These are the views a team lead tends to need when two people ask for the same week. The overlap check does not help there: it compares one employee's requests only, so a manager still decides whether two colleagues may be away together.

## What is not built?

The package keeps records and decisions. It does not do these things:

- No leave balances, allowances, accrual or carry-over.
- No public holiday calendar. You type the number of working days yourself.
- No half days as a separate setting and no hours-based leave.
- No payroll, payslips, contracts with history, recruitment or appraisals.
- No notice to the manager is defined in the package.

The [people specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/people.md) designs balances, ledgers, attendance and more. It is a draft that describes plans, not the package you install today. The [roadmap](/roadmap/) is the place to watch.

## How would a small team start?

Create a department or two, then an employee record for each person, and fill in the obop user name for those who sign in. Give everyone `hr.user`, give the person who decides on leave `hr.manager`, and grant `hr.special_reader` only to someone who has a reason to read health or union data. Then let one person file a test request, approve it, and check what a colleague can see. If you host obop yourself, the pay and health fields are in your database, so plan [backups and restores](/blog/backups-restore-and-migrations/) and consider [two-factor sign-in](/blog/two-factor-sign-in-and-passkeys/) for managers. Keep a separate place for balances until the package has them, and say so to your team.

## What to read next

- [Expense claims in obop](/blog/expense-claims-in-obop/).
- [Projects and timesheets](/blog/projects-and-timesheets-in-obop/).
- [Agent tokens, scopes and revocation](/blog/obop-agent-tokens-scopes-and-revocation/).
- [What obop is and is not yet](/blog/what-obop-is-and-is-not-yet/).
