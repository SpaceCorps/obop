//! Money booked or billed wrongly, checked through the command layer of a whole app: invoices,
//! credit notes, orders, bank matching and time billing. One binary, so that it links once.

mod bank;
mod booking;
mod credit;
mod currency;
mod dates;
mod finance;
mod open_items;
mod orders;
mod periods;
mod prices;
mod support;
mod time;
mod vat;
