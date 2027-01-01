//! What came back, and whether the call certainly did nothing. Only that releases a claim:
//! when in doubt the outcome is unknown, and an unknown call is never sent again on its own.

/// Why there is no answer to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    // Nothing left the program.
    HeldBack,
    BadUrl,
    HostNotAllowed,
    BlockedAddress,
    Unresolved,
    RequestTooLarge,
    // It may have reached the other side.
    Redirect,
    ResponseTooLarge,
    Timeout,
    Transport,
    Unreadable,
    /// The process stopped between writing the call down and reading its answer.
    Interrupted,
}

impl Failure {
    pub const ALL: [Failure; 12] = [
        Self::HeldBack,
        Self::BadUrl,
        Self::HostNotAllowed,
        Self::BlockedAddress,
        Self::Unresolved,
        Self::RequestTooLarge,
        Self::Redirect,
        Self::ResponseTooLarge,
        Self::Timeout,
        Self::Transport,
        Self::Unreadable,
        Self::Interrupted,
    ];

    /// Whether the request certainly never left.
    pub fn before_sending(self) -> bool {
        match self {
            Self::HeldBack
            | Self::BadUrl
            | Self::HostNotAllowed
            | Self::BlockedAddress
            | Self::Unresolved
            | Self::RequestTooLarge => true,
            Self::Redirect
            | Self::ResponseTooLarge
            | Self::Timeout
            | Self::Transport
            | Self::Unreadable
            | Self::Interrupted => false,
        }
    }

    /// The reason category written to the log.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HeldBack => "held_back",
            Self::BadUrl => "bad_url",
            Self::HostNotAllowed => "host_not_allowed",
            Self::BlockedAddress => "blocked_address",
            Self::Unresolved => "unresolved",
            Self::RequestTooLarge => "request_too_large",
            Self::Redirect => "redirect",
            Self::ResponseTooLarge => "response_too_large",
            Self::Timeout => "timeout",
            Self::Transport => "transport",
            Self::Unreadable => "unreadable",
            Self::Interrupted => "interrupted",
        }
    }
}

/// What the sender of a call got.
#[derive(Debug, Clone, Copy)]
pub enum Answer<'a> {
    Status { status: u16, body: &'a [u8] },
    Failed(Failure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Failed(Failure),
    Status(u16),
    /// A success status without the proof the operation asks for.
    NoProof {
        status: u16,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The other side did it. The claim stands. `id` is what it made, when the operation's
    /// proof is an id.
    Accepted { id: Option<u64> },
    /// Nothing was done: nothing left, or the answer says so. The claim may be released.
    Released(Reason),
    /// It may or may not have happened. The claim stands until a person settles it.
    Unknown(Reason),
}
