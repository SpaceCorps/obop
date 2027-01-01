// The line under an app's name on the home screen: a few words, at most 40 characters, so that a tile
// holds it on two lines (U053). Where the website has a tagline for the app, these are its words
// (web/apps/site/data/apps.ts). An app not listed here (a custom or third-party module) shows its
// summary there instead (`appBlurb`).
import { msgx, tx } from "@obop/ui";

const TAGLINES: Record<string, string> = {
  accounting: msgx("app tagline", "Ledger and journals"),
  accounting_se: msgx("app tagline", "Swedish VAT and voucher series"),
  appointments: msgx("app tagline", "Bookable resources"),
  base: msgx("app tagline", "People and companies"),
  calendar: msgx("app tagline", "Plan meetings together"),
  connectors: msgx("app tagline", "Connect your other tools"),
  crm: msgx("app tagline", "Follow your sales leads"),
  dashboards: msgx("app tagline", "Reports and charts"),
  documents: msgx("app tagline", "Files and folders"),
  ecommerce: msgx("app tagline", "Online store"),
  email_marketing: msgx("app tagline", "Campaigns"),
  equipment: msgx("app tagline", "Company devices and software"),
  events: msgx("app tagline", "Events and attendees"),
  expenses: msgx("app tagline", "Claims and approvals"),
  field_service: msgx("app tagline", "Jobs on site"),
  fleet: msgx("app tagline", "Vehicles and drivers"),
  helpdesk: msgx("app tagline", "Support tickets"),
  hr: msgx("app tagline", "Employees and leave"),
  inventory: msgx("app tagline", "Stock and warehouses"),
  invoicing: msgx("app tagline", "Bill your customers"),
  jobs: msgx("app tagline", "Scheduled background work"),
  knowledge: msgx("app tagline", "Articles and guides"),
  mail: msgx("app tagline", "Outgoing email and templates"),
  manufacturing: msgx("app tagline", "Bills of materials"),
  mileage: msgx("app tagline", "Trips and their review"),
  planning: msgx("app tagline", "Shifts and resources"),
  pos: msgx("app tagline", "Shop tills"),
  product: msgx("app tagline", "Your products and prices"),
  projects: msgx("app tagline", "Projects and tasks"),
  purchase: msgx("app tagline", "Vendors and purchase orders"),
  sales: msgx("app tagline", "Quotations and orders"),
  sign: msgx("app tagline", "Simple e-signatures"),
  subscriptions: msgx("app tagline", "Plans and subscriptions"),
  timesheets: msgx("app tagline", "Time and approval"),
  venue_bookings: msgx("app tagline", "Performer and stage bookings"),
  website: msgx("app tagline", "Pages and contact form"),
};

/** The app's short line in the reader's language; `undefined` for an app without one. */
export function appTagline(id: string): string | undefined {
  const line = Object.hasOwn(TAGLINES, id) ? TAGLINES[id] : undefined;
  return line === undefined ? undefined : tx("app tagline", line);
}
