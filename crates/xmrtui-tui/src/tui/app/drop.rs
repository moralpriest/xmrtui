use super::*;

impl Drop for App {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut *self.u_password);
        zeroize::Zeroize::zeroize(&mut *self.u_passphrase);
        zeroize::Zeroize::zeroize(&mut *self.u_seed);
        if let Some(ref mut words) = self.pending_backup {
            zeroize::Zeroize::zeroize(&mut **words);
        }
    }
}

/// Identifies whichever modal overlay is currently open on [`App`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OverlayKind {
    Seed,
    Donate,
    Request,
    ContactAdd,
    Contact,
    Asset,
    Payout,
    Fiat,
    Keys,
    Account,
    Lang,
    Theme,
    Fee,
    Network,
}
