//! The switch that keeps an instance from calling out (D117).
//!
//! A free trial is an instance that anybody can start with a mail address. The provisioner gives
//! it `OBOP_CONNECTORS_OUTBOUND=trial`, and the client of the connectors then refuses every call
//! before it looks up a name: mail, webhooks, pulls, connected accounts, shop payments. The
//! clients of other jobs (the assistant's model, signing in, updates) do not read the setting.

/// The setting a server reads the switch from.
pub const OUTBOUND_ENV: &str = "OBOP_CONNECTORS_OUTBOUND";

/// Whether the connectors of an instance may reach the outside.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Outbound {
    #[default]
    Open,
    /// The instance is a free trial.
    Trial,
    /// The operator of the server switched it off.
    Off,
}

impl Outbound {
    /// Read the setting: not set, empty or `on` is open and `trial` is a free trial. Any other
    /// value is off, so that a typing error does not open what was meant to be shut.
    pub fn parse(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            None | Some("" | "on") => Self::Open,
            Some("trial") => Self::Trial,
            Some(_) => Self::Off,
        }
    }

    /// The value of the setting, as [`Outbound::parse`] reads it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "on",
            Self::Trial => "trial",
            Self::Off => "off",
        }
    }

    /// What a person is told when the switch holds a call back; `None` when nothing does.
    pub fn refusal(self) -> Option<&'static str> {
        match self {
            Self::Open => None,
            Self::Trial => Some(
                "not in a free trial: mail, webhooks and connections to other services are switched off",
            ),
            Self::Off => Some(
                "switched off on this server: mail, webhooks and connections to other services (OBOP_CONNECTORS_OUTBOUND)",
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_that_is_not_known_is_off_and_never_open() {
        for open in [None, Some(""), Some("on"), Some(" on ")] {
            assert_eq!(Outbound::parse(open), Outbound::Open, "{open:?}");
        }
        assert_eq!(Outbound::parse(Some("trial")), Outbound::Trial);
        for off in ["off", "0", "false", "no", "ON", "Trial", "trail", "1"] {
            assert_eq!(Outbound::parse(Some(off)), Outbound::Off, "{off:?}");
        }
        for v in [Outbound::Open, Outbound::Trial, Outbound::Off] {
            assert_eq!(Outbound::parse(Some(v.as_str())), v);
            assert_eq!(v.refusal().is_none(), v == Outbound::Open);
        }
        assert_eq!(OUTBOUND_ENV, "OBOP_CONNECTORS_OUTBOUND");
    }
}
