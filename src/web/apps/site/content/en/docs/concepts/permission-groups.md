---
title: "Permission groups"
description: "Permission groups in obop are names like crm.user and invoicing.manager. Models, fields and actions each name the group that may use them, and agent tokens can only narrow their owner's groups."
---

A **permission group** is a name of the form `module.role`, for example `crm.user`, `helpdesk.agent` or `invoicing.manager`. A group exists as soon as something refers to it. Users hold groups, and so do agent tokens.

## Where a group is named

1. **Model:** `read_group` allows `get`, `list` and `search`. `write_group` allows `create`, `bulk_create`, `update`, `delete`, `bulk_upsert` and `bulk_delete`.
2. **Field:** `group` says who sees the field. It defaults to the model's read group. A field a caller cannot read is not even described to them.
3. **Action:** `group` says who may run a workflow step. It defaults to the model's write group. This is how posting or paying can need a stricter group than editing.

## Conventions

`<module>.user` is the day-to-day role and `<module>.manager` handles configuration and approvals. A third group such as `approver` appears only when someone who enters a thing must not be the person who releases it.

`platform.admin` satisfies every permission check for a person, but an agent token can only be scoped to groups the person holds by name. The first user of an instance that a control plane created holds `platform.admin`, and it is what lets someone install modules.

## Users and agents

A person's groups are set when the user is created (`obop admin create NAME --groups a,b`, or `--all-groups`) and changed later by an administrator in Customize > Security > People, with `obop admin groups NAME --groups a,b`, or over REST. Only groups the installed modules declare can be given, a change reaches the person's open sessions at their next request, and every change is in the security log with the groups before and after. An agent token is created with a list of scopes, which are groups, and it can only narrow what its owner may do: asking for a group that is not on the owner's account is refused, except that an administrator, whose `platform.admin` already allows every group, may name any group the instance has. A token always lists its groups; there is no token for "everything". An agent cannot create tokens itself.

An unknown command, a hidden command and a forbidden command all answer `404 not found`, so a caller cannot probe which commands exist.

## Read-only models

A model can be marked `read_only = true` in its package file. Its records are then written by the app that owns it, through a publisher account, and by nobody by hand. Only an account that holds the model's `write_group` **by name** may call `create`, `bulk_create`, `update`, `delete`, `bulk_upsert` or `bulk_delete`, and the same rule holds on REST, MCP and the command line. `platform.admin` does not count: an administrator who has not been given the group is refused with `403` and the code `denied`, and `/api/meta` says `read_only: true` with every `can_*` flag false, so the back office shows the records without New, Edit, Delete or Import. Reading is unchanged. An administrator can still grant themselves the group, which is recorded as a change of that person's groups.

## Limits

Groups decide which models, fields and actions a person can use. Which records they see can be limited further by row rules, which an app declares per model (`[model.access]` in its package file). A model with no row rule shows every record to everyone who can read it. A row rule can also name groups (`see_all_group`) whose holders see every record. CRM, Sales and Invoicing restrict records by ownership and manager role. Order and invoice lines follow the parent. Shared catalogues and accounting books remain visible to the corresponding groups. In Knowledge, ordinary readers can see their own articles and those shared with the workspace or made public. Review unassigned records as a manager after upgrading.

See [Create an agent token](/docs/agents/tokens/) and [Safety best practices](/docs/agents/safety/).
