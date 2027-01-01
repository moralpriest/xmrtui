pub struct MenuItem {
    pub name: &'static str,
    pub desc: &'static str,
    /// Offered on the unlock screen too.
    pub locked_ok: bool,
}

impl MenuItem {
    /// Other spellings `/` accepts for this command. Kept here so the
    /// palette can find and name them as well as `parse` can run them.
    pub fn aliases(&self) -> &'static [&'static str] {
        match self.name {
            "rm" => &["delete"],
            "outputs" => &["coins"],
            "account" => &["acct", "accounts"],
            "local" => &["cuprate"],
            "service" => &["svc"],
            "miner" => &["mine"],
            "donate" => &["tip"],
            "connect" => &["node", "nodes"],
            "theme" => &["themes"],
            "lang" => &["language"],
            "keys" => &["viewkey", "spendkey"],
            "key-images" => &["keyimages", "key_images"],
            "contact" => &["contacts"],
            "exit" => &["quit", "q"],
            _ => &[],
        }
    }
}

pub const COMMANDS: &[MenuItem] = &[
    MenuItem {
        name: "create",
        desc: "new wallet",
        locked_ok: true,
    },
    MenuItem {
        name: "restore",
        desc: "restore from seed",
        locked_ok: true,
    },
    MenuItem {
        name: "open",
        desc: "open wallet file — /open [name]",
        locked_ok: true,
    },
    MenuItem {
        name: "rm",
        desc: "delete a wallet file — /rm <name> (asks for the password)",
        locked_ok: true,
    },
    MenuItem {
        name: "rename",
        desc: "rename a wallet file — /rename <old> <new> (asks for the password)",
        locked_ok: true,
    },
    MenuItem {
        name: "send",
        desc: "pay someone — /send [amount] [address] [from <subaddress>], /send + for several",
        locked_ok: false,
    },
    MenuItem {
        name: "sweep",
        desc: "empty an address to one address — /sweep <address> [below <xmr>] [tx <txid>] [from <subaddress>]",
        locked_ok: false,
    },
    MenuItem {
        name: "outputs",
        desc: "coins: freeze one, pick the ones a send spends — /outputs",
        locked_ok: false,
    },
    MenuItem {
        name: "account",
        desc: "accounts — /account [N | new <label> | name <label>]",
        locked_ok: false,
    },
    MenuItem {
        name: "receive",
        desc: "address + QR — /receive [new|main|N]",
        locked_ok: false,
    },
    MenuItem {
        name: "request",
        desc: "ask for an amount — /request [amount] opens the card (a)",
        locked_ok: false,
    },
    MenuItem {
        name: "swap",
        desc: "instant exchange — cyphergoat or ghostswap (g on /swap)",
        locked_ok: false,
    },
    MenuItem {
        name: "donate",
        desc: "tip the project — /donate [amount] (a normal send)",
        locked_ok: true,
    },
    MenuItem {
        name: "connect",
        desc: "daemons — /connect [label | url | local] (aliases: /node, /nodes)",
        locked_ok: true,
    },
    MenuItem {
        name: "local",
        desc: "the node this app can run itself — /local (state, height, log)",
        locked_ok: false,
    },
    MenuItem {
        name: "service",
        desc: "run the local node under systemd — /service [install|remove|status]",
        locked_ok: false,
    },
    MenuItem {
        name: "bootstrap",
        desc: "P2P mainnet node bootstrap over QUIC — /bootstrap [send|receive <ticket>]",
        locked_ok: true,
    },
    MenuItem {
        name: "watch",
        desc: "watch-only background payment alerts — /watch [enable [mins]|disable|status]",
        locked_ok: false,
    },
    MenuItem {
        name: "miner",
        desc: "solo-mine to this wallet — /miner [threads] (enter start/stop)",
        locked_ok: false,
    },
    MenuItem {
        name: "network",
        desc: "show / switch network — /network [mainnet|stagenet|testnet]",
        locked_ok: true,
    },
    MenuItem {
        name: "theme",
        desc: "colour scheme — /theme opens the picker, /theme <name> sets",
        locked_ok: true,
    },
    MenuItem {
        name: "lang",
        desc: "UI language — /lang [en|es|fr|de|pt|ru|zh|ja]",
        locked_ok: true,
    },
    MenuItem {
        name: "set",
        desc: "settings — /set theme|fiat|lock|sound|tor|local|swap|failover|auto-update <value>",
        locked_ok: false,
    },
    MenuItem {
        name: "tor",
        desc: "route daemons and swaps through tor — /tor [on|off|only]",
        locked_ok: true,
    },
    MenuItem {
        name: "fiat",
        desc: "quote currency — /fiat opens the list, /fiat <code|off> sets",
        locked_ok: true,
    },
    MenuItem {
        name: "sound",
        desc: "play a payment cue — /sound [receive|send]",
        locked_ok: true,
    },
    MenuItem {
        name: "stealth",
        desc: "hide amounts, balances and addresses — s",
        locked_ok: true,
    },
    MenuItem {
        name: "seed",
        desc: "show the 25-word seed again — /seed (asks for the password)",
        locked_ok: false,
    },
    MenuItem {
        name: "keys",
        desc: "export private view & spend key hex — /keys",
        locked_ok: false,
    },
    MenuItem {
        name: "key-images",
        desc: "export/import key images for watch-only accounting — /key-images export|import [path]",
        locked_ok: false,
    },
    MenuItem {
        name: "password",
        desc: "re-encrypt the wallet file — /password",
        locked_ok: false,
    },
    MenuItem {
        name: "lock",
        desc: "drop the keys, keep the wallet file — ⌃L",
        locked_ok: false,
    },
    MenuItem {
        name: "close",
        desc: "close the wallet to the wallet list — w / ⌃W",
        locked_ok: false,
    },
    MenuItem {
        name: "sort",
        desc: "activity order — /sort [date|amount|fiat|address|direction] [asc|desc]",
        locked_ok: false,
    },
    MenuItem {
        name: "fee",
        desc: "fee priority — /fee [low|normal|elevated|priority]",
        locked_ok: true,
    },
    MenuItem {
        name: "check",
        desc: "check a tx key — /check <txid> <tx key> <address>",
        locked_ok: true,
    },
    MenuItem {
        name: "note",
        desc: "note on the selected transaction — /note [text]",
        locked_ok: false,
    },
    MenuItem {
        name: "name",
        desc: "name the address on screen — /name [text] (bare clears)",
        locked_ok: false,
    },
    MenuItem {
        name: "find",
        desc: "filter activity — /find [text] (bare clears)",
        locked_ok: false,
    },
    MenuItem {
        name: "export",
        desc: "activity as CSV — /export [path]",
        locked_ok: false,
    },
    MenuItem {
        name: "backup",
        desc: "encrypted wallet copy — /backup [path]",
        locked_ok: false,
    },
    MenuItem {
        name: "copy",
        desc: "copy the address on screen (OSC52)",
        locked_ok: false,
    },
    MenuItem {
        name: "save",
        desc: "save wallet now",
        locked_ok: false,
    },
    MenuItem {
        name: "contact",
        desc: "address book — /contact [add <name> <address> | rm <name>]",
        locked_ok: false,
    },
    MenuItem {
        name: "rescan",
        desc: "re-read the chain — /rescan <height|date>",
        locked_ok: false,
    },
    MenuItem {
        name: "update",
        desc: "check for and install a newer release — /update [on|off]",
        locked_ok: true,
    },
    MenuItem {
        name: "debug",
        desc: "event log — /debug [clear]",
        locked_ok: true,
    },
    MenuItem {
        name: "exit",
        desc: "save + leave — q",
        locked_ok: true,
    },
];

pub enum Parsed {
    Send {
        amount: Option<String>,
        dest: Option<String>,
        /// `/send … from <subaddress>`: spend only from that address and
        /// return change there. Absent means the aggregate wallet.
        from: Option<String>,
        /// `/send +` opens the multi-recipient form instead of taking
        /// arguments: a batch is not a command line.
        multi: bool,
    },
    /// `/sweep <address> [below <xmr>] [tx <txid>] [from <subaddress>]`.
    /// The amount is the wallet's, not the typist's: a sweep has none to
    /// give. `tx` narrows the sweep to the outputs one transaction
    /// created; `from` narrows it to one address.
    Sweep {
        dest: String,
        below: Option<String>,
        tx: Option<String>,
        from: Option<String>,
    },
    /// A `/sweep` line of the wrong shape. Named rather than `None` so
    /// the handler can show the usage instead of "unknown command".
    SweepUsage,
    /// `/outputs`: the coin-control pane.
    Outputs,
    Account {
        action: Option<String>,
        label: Option<String>,
    },
    /// `/local`: the Cuprate node this binary can run, on its own screen.
    Local,
    /// `/update [on|off]`: check for a newer release or toggle auto-update on launch.
    Update {
        action: Option<String>,
    },
    /// `/service [install|remove|status]`: the same child, under the user's
    /// systemd instead of this process. Bare reports what is installed.
    Service {
        action: Option<String>,
    },
    /// `/bootstrap [send|receive <ticket>]`: P2P mainnet chain transfer over QUIC/UDP.
    Bootstrap {
        action: Option<String>,
        ticket: Option<String>,
    },
    /// `/watch [status|install <password-file> [mins]|remove]`: watch-only
    /// background sync and desktop payment notifications via systemd user timer.
    Watch {
        action: Option<String>,
        arg1: Option<String>,
        arg2: Option<String>,
    },
    /// `/miner [threads]`: solo mining on its own screen. An optional
    /// thread count: a bare `/miner` just opens the pane, where Enter
    /// starts and stops the search.
    MinerPool {
        addr: Option<String>,
    },
    Miner {
        threads: Option<String>,
    },
    /// `/donate [amount]`: a tip, sent through the normal review.
    Donate {
        amount: Option<String>,
    },
    Receive {
        arg: Option<String>,
    },
    /// `/request [amount]`: the receive pane's QR asks for this amount. Bare
    /// clears it, which is also how a wrong amount is undone.
    Request {
        amount: Option<String>,
    },
    Swap,
    Connect {
        arg: Option<String>,
    },
    Network {
        arg: Option<String>,
    },
    Lang {
        name: Option<String>,
    },
    Theme {
        name: Option<String>,
    },
    /// `/sound [receive|send]`: hear a cue without waiting for the event
    /// that normally plays it.
    Sound {
        cue: Option<String>,
    },
    /// `/fiat [code|name|off]`. Bare opens the list of currencies, which
    /// is the question behind typing it: what can I quote?
    Fiat {
        arg: Option<String>,
    },
    /// `/stealth [on|off]`. Bare reports the state rather than flipping
    /// it: `s` is the toggle, and a command that silently flips is how a
    /// screen ends up hidden at the wrong moment.
    Stealth {
        arg: Option<String>,
    },
    Set {
        key: String,
        value: String,
    },
    /// `/tor [on|off|only]`: the same setting as `/set tor <value>`, under
    /// the name people reach for first. The value is optional because a
    /// bare `/tor` reports the mode rather than switching it — `only`
    /// refuses clearnet daemons, and a privacy switch is not a toggle.
    Tor {
        arg: Option<String>,
    },
    /// `/sort [column] [direction]`. Both optional: a bare `/sort` steps
    /// through the columns, which is the keyboard path to what clicking a
    /// header does.
    Sort {
        key: Option<String>,
        dir: Option<String>,
    },
    /// `/fee [level]`. A level may be a word; bare `/fee` opens the
    /// picker.
    Fee {
        arg: Option<String>,
    },
    /// `/check <txid> <tx key> <address>`: verify a proof someone handed
    /// over. The triple is what `p` copies from a send.
    Check {
        txid: String,
        tx_key: String,
        address: String,
    },
    /// A `/check` line missing one of the three. Named rather than `None`
    /// so the handler can show the usage instead of "unknown command".
    CheckUsage,
    /// `/note [text]`. The whole rest of the line is the note, spaces
    /// included: prose is not an argument list.
    Note {
        text: String,
    },
    /// `/name [text]`. Prose like a note: `rent`, `gifts from mum`.
    /// Bare clears the name, which is also how a mistake is undone.
    Name {
        text: String,
    },
    /// `/find [text]`. Also prose: a note is what people search for.
    Find {
        text: String,
    },
    /// `/contact [add <name> <address> | rm <name> | list]`. The rest of
    /// the line is kept whole: a contact's name may contain spaces, and
    /// splitting it word by word would break `alice smith`.
    Contact {
        rest: String,
    },
    /// `/export [path]`. A path can contain spaces, so it is prose too.
    Export {
        path: Option<String>,
    },
    /// `/backup [path]`: an explicit copy of the encrypted wallet file.
    /// Like `/export`, the path is prose.
    Backup {
        path: Option<String>,
    },
    Copy,
    /// `/password`: re-encrypt the wallet file under a new password.
    Password,
    /// `/seed`: show the 25 words the open wallet restores from.
    Seed,
    Keys,
    /// `/key-images export [path]` or `/key-images import <path>`.
    /// The path is prose, like `/export` and `/backup`.
    KeyImages {
        action: Option<String>,
        path: Option<String>,
    },
    /// `/lock`. Same as `^L`: drop the wallet and ask for the password
    /// again.
    Lock,
    /// `/close`. Same as `^W`: drop the wallet and return to the wallet
    /// list.
    Close,
    Save,
    Rescan {
        height: Option<String>,
    },
    UnlockMode(UnlockModeCmd, Option<String>),
    /// `/rm <name>`. The name cannot be omitted: pointing at a row is not
    /// a confirmation.
    WalletDelete {
        name: Option<String>,
    },
    /// `/rename <old> <new>`.
    WalletRename {
        from: Option<String>,
        to: Option<String>,
    },
    Debug {
        clear: bool,
    },
    Quit,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum UnlockModeCmd {
    Create,
    Restore,
    Open,
}
