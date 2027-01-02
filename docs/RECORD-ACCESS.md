# Moving to record access by app

The **Access** control on a person in **Customize → People** grants User or Manager within an app. A manager needs the base role too. The picker supplies both. Grant CRM, Sales and Invoicing separately. Keeping a person's Sales access does not give them access to Invoicing. A token must also have the relevant groups in scope.

The command layer applies the same checks to the back office, REST, MCP, CLI, bulk calls, searches, aggregates, reference selection and history. A hidden record answers like a missing one. Shared directories still use their own field and command groups. A manager can assign work without giving the recipient a manager role.

## Upgrade checklist

1. Take a verified backup. Review `obop modules plan ID` for each installed package and check who has its manager role. Resolve disagreements about who should own old records before assigning them. The executable update changes built-in CRM, Sales and Invoicing. Upgrade HR to 0.4.1 or newer before Planning and Field Service. Upgrade each installed package with `obop modules update ID` to apply the corresponding row rules.
2. As a manager, open the list, export the rows and keep the ids of the unassigned records. For a large list use `obop call --all sale_order search` with the instance database and a manager token. Check the final `_stream_end` marker. Use the actual login name, including case. Never infer ownership from a customer name or an email address.
3. For each model make a UTF-8 CSV with the header `id,owner` and one record per line. Use `id,salesperson` for leads, `id,cashier` for POS sessions or `id,assignee` for tickets. Use up to 1,000 rows per file. Assign the parent once for an order or invoice. All its lines follow it.
4. With `OBOP_DATABASE_URL` and `OBOP_TOKEN` set for the instance and manager, preview the changes and inspect the row results. After review, apply the same file. The id key never inserts an unknown id.

```sh
obop upsert sale_order orders.csv --by id --dry-run
obop upsert sale_order orders.csv --by id
```

5. Check the list and an individual record as the assignee and as a second user. A manager can still see unassigned records. Historical records protected against editing, including posted invoices, stay protected. Leave them to managers where the ownership update is refused. Reverting to older code or a package without the new rules can broaden access immediately.

## Who sees each record

| App | Ordinary role | Broader access |
| --- | --- | --- |
| CRM | Leads assigned to the login in `salesperson` | `crm.manager` |
| Sales, Invoicing | Own orders or invoices, including their lines | `sales.manager` or `invoicing.manager` respectively. The caller confirming a sale owns its draft invoice. Cancelling an order cannot cancel someone else's draft without access. |
| Projects, Events, Email Marketing | Owners and the logins listed in `members`, including child rows. Task assignees also see their own tasks, including standalone private ones | The corresponding app manager. Members need the app role too. |
| Helpdesk | Tickets assigned to the agent, plus the unassigned queue | `helpdesk.manager` |
| Knowledge, Website | Own records and workspace or public articles or published pages and posts | Managers assign incoming website submissions. Publishing rules for anonymous website visitors remain separate. |
| Planning, Field Service | Assigned owner login and open shifts | The corresponding manager. Give schedulers HR read access to copy the linked employee login on assignment. When no login is available, the person making the assignment becomes the owner. Assign older records explicitly. Changing an employee login that moves existing records also needs write access to the affected apps. |
| POS | Cashier's sessions and their orders, order lines, payments and cash movements | `pos.manager`. A till's opening balance carries across cashiers. |
| eCommerce, Appointments, Venue Bookings, Sign DocuSeal, Subscriptions | Assigned owner, including the lines and payments of an online order | Managers can review and assign incoming orders and unowned events. |
| Equipment | Items and software tools are shared within `equipment.user` when `members` is empty. A manager can restrict one to listed logins. Handovers and seats follow their item or tool. | Managers see all, and approvers can also see restricted items. Receipts and prices remain separately protected. |
| Fleet, Purchase, Inventory, Manufacturing | Assigned vehicles, drivers, purchase orders, stock moves or production runs and their children | Managers, plus the existing approval role for vehicles |
| Mileage | Own trips | Reviewers see trips eligible for review. Private trips remain hidden from reviewers. |
| HR, Expenses, Timesheets, Documents, Sign, Dashboards | Existing rules for the applicant, employee, worker, document confidentiality, signature source or dashboard sharing | The app's existing manager or finance grants |
| Accounting, Swedish accounting | The accounting role reads the shared books and posted amounts for booking and bank matching. Posting and approvals retain their own groups. | Accounting manager and approver grants remain separate. |

To bill time, grant `invoicing.user`, `timesheets.user`, `timesheets.manager` and read access to the project. Anyone who can read the time entry and holds `invoicing.user` can check whether it has been billed. The invoice link requires access to the invoice itself.

Reference data such as contacts, products, staff directories, stock locations and resources stays shared within its named app role. Keeping the books and shared catalogs complete avoids partial totals and broken references. The coverage test in `src/crates/kernel/obop-pkg/tests/record_access.rs` lists each role-shared package model. New models require a row rule or an explicit entry there.
