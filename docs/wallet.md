# How the wallet works

This is the reference for what xmrtui does today, in the order a wallet's
life goes: keys, the file on disk, locking, scanning, spending, receiving,
the activity list, pricing, swaps, daemons. It describes the code in
`crates/xmrtui-core` (all the behaviour) and how the two front ends —
`xmrtui` (terminal UI) and `xmrtui-mcp` (agent server) — expose it.

`README.md` is the tour. This file is the manual.

## One core, two front ends

| Crate | Binary | What it is |
| --- | --- | --- |
| `xmrtui-core` | — | keys, encrypted store, scanning, sends, swaps, daemon transport, curated nodes, headless `Session` |
| `xmrtui-tui` | `xmrtui` | ratatui chrome, panes, key routing, forms |
| `xmrtui-mcp` | `xmrtui-mcp` | MCP over stdio: `get_balance`, `get_address`, `list_addresses`, `new_subaddress`, `list_transactions`, `get_keys`, `get_tx_key`, `check_tx_key`, `validate_address`, `quote_swap`, `create_swap`, `swap_status`, `send` |

Nothing that needs a screen lives in the core. The MCP server and the TUI
therefore cannot disagree about what a balance or a fee means: both call
`xmrtui_core::wallet::OpenWallet`.

## Keys

A wallet is two 32-byte scalars:

- **spend** — the secret that signs. Restored directly from a seed.
- **view** — derived deterministically as `Keccak256(spend) mod l`, so it
  is never stored separately and never typed.

Edwards-point public keys come from these; the address is the usual
Monero base58 encoding of the public spend/view pair with a network byte.

### Seeds

Seeds are 25 words (24 plus checksum) or 24 words without one, in any of
Monero's 13 mnemonic languages. Parsing tries English first, then the
other twelve; if the pasted text does not parse it is retried lowercased,
so an up-cased seed still restores while German's capitalised nouns keep
working. Zero-width characters are dropped and runs of whitespace
collapse, because seeds get pasted out of chat windows that wrap them.

A raw `SPENDHEX:VIEWHEX` pair restores the same keys without words. It
carries no passphrase (see below) and is refused if one is typed.

### Seed passphrases (the "seed offset")

Monero allows a passphrase at creation. It is not a second password on
the file; it changes the keys themselves:

```
words encode   spend + cn_slow_hash(passphrase)   (variant 0, reduced mod l)
restore does   spend = words - cn_slow_hash(passphrase)
```

So the same 25 words with a different passphrase are a different wallet,
usually empty. Empty passphrase means a plain seed, exactly as wallet2
treats it.

This is behind the `seed-passphrase` cargo feature because it needs
CryptoNight v0, which xmrtui gets from Monero's own C (`cryptonight-rs`):

```bash
cargo build --release -p xmrtui-tui --features seed-passphrase
```

- With the feature, create and restore forms have a masked `passphrase`
  field. Creating with one prints words that only restore alongside the
  passphrase, and the backup screen says so in the error colour.
- Without it, the field is not drawn at all, and core returns an error
  rather than deriving a wallet from words it cannot decode. Silently
  ignoring the passphrase is the one outcome that looks like lost funds.
- That build needs a C compiler and an x86_64 CPU with AES-NI. Default
  builds stay Rust-only and portable.

Because the passphrase is only needed to turn words into keys, it is not
stored anywhere. The wallet file holds the derived keys, encrypted with
the file password; reopening a wallet never asks for the seed passphrase
again. Losing either the words or the passphrase loses the wallet: there
is nothing in the file to recover it from.

## The wallet file

`~/.xmrtui/wallets/<name>.xmrw`, one file per wallet. Name it at the
unlock screen or with `/open <name>`.

The lock screen is the shelf: it lists the files it finds, `↑↓` moves the
highlight, and enter asks for that wallet's password — the name field is
already filled in, so unlocking is one typed secret and no filename.
`/open <name>` stays for a name that is not on the list.

On that screen the shelf has one key per action, acting on the highlighted
file: `c` opens the create form, `r` starts a rename at the prompt with the
old name already in it, and `d` deletes. Rename and delete both open a
card that asks for that wallet's file password first, because the file is
the only copy of those keys. `/create`, `/rename` and `/rm` remain the
same actions spelled out.

A create or restore form with a name that already exists says so as the
name field is left, not when the form is submitted: the password, the
seed and the daemon are not worth typing into a form that cannot go
through. No wallet is ever replaced by creating over it — `/open` is how
an existing file is used.

Files are managed while no wallet is open, so nothing can be saved over
the change: `/rm <name>` (or `d` on the shelf) opens a confirmation card
that deletes the file only after that wallet's file password is entered,
and `/rename <old> <new>` asks for the old wallet's password before moving
it, refusing a target name that already exists. A name is a file name, not a path — a separator or `..` is
rejected rather than resolved.

### Container

```
"XMRWAL02"    8 bytes, magic and layout version
m_cost        4 bytes (u32 LE), Argon2id memory in KiB (default 65536 = 64 MiB)
t_cost        4 bytes (u32 LE), Argon2id iterations (default 3)
p_cost        4 bytes (u32 LE), Argon2id lanes (default 1)
salt         16 bytes, fresh random per save
nonce        12 bytes, fresh random per save
ciphertext   ChaCha20-Poly1305 over the plaintext below, with the full
             48-byte header authenticated as AEAD Associated Data (AAD)
```

The key is `Argon2id(password, salt, 32 bytes)` using the parameters stored in
the header (default 64 MiB, 3 passes, 1 lane). Because the entire 48-byte
header is bound as AEAD Associated Data, tampering with the magic or KDF
parameters fails authentication. The password is never written to disk, never
logged, and is zeroized after the key is derived; derived keys are best-effort
locked in physical RAM (`mlock`/`VirtualLock`) and zeroized on drop. Every save
re-randomises salt and nonce and atomically rewrites the file (`0600`, `fsync`,
rename).

### Plaintext layout

The layout is append-only: fields are added at the end and older files
simply end earlier, in which case the reader supplies a default. This is
why the format has no version bump and why a wallet written by an older
build always opens.

In order:

1. network byte, `restore_height`, `scanned`
2. spend and view scalars
3. outputs: serialized output, amount, seen height, spent flag, key image
4. seen key images/one-time keys (the de-duplication set)
5. history: kind, height, amount, txid, label
6. restore hint (a date or txid typed instead of a height)
7. start-at-tip flag
8. near-tip scan region (`lo`, `done`)
9. subaddress coverage (minor lookahead, accounts)
10. block time per history entry
11. next subaddress index to hand out
12. fee and raw signed hex per history entry
13. notes, keyed by transaction hash
14. subaddress names, `(account, minor)` plus the text, sorted by index
15. frozen key images, sorted — the coins `/outputs` keeps out of every
    automatic spend
16. coin names, key image plus the text, sorted by key image
17. tx keys, transaction hash plus the per-transaction secret key,
    sorted by hash — only sends this wallet built have one
18. deleted account indices, sorted

Notes are keyed by txid rather than row on purpose: a rescan rebuilds the
history, and a note must follow its payment, not whatever now sits at
that index. Opening a file with unexpected trailing bytes fails loudly so
an older binary cannot silently strip newer metadata on save.

Wallet files and exports are created `0600` on Unix.

### Other files under `~/.xmrtui`

| Path | Contents |
| --- | --- |
| `wallets/<name>.xmrw` (+ `.lock`) | encrypted wallet (`0600`) and lock file |
| `restore-index` | plain text `fingerprint -> earliest receive height`, so restoring a seed this machine has scanned starts near its funds instead of block 0 (`0600`) |
| `node` | daemon that last answered, one `<network> <url>` row per network; never holds a login |
| `node-auth` | daemon logins, JSON `host:port -> [user, pass]`, `0600` (plain text: Digest needs the original password) |
| `tor` | `off`, `on` or `only` — whether daemons go through Tor, `0600` |
| `tor.pid`, `tor.log` | PID and stdout/stderr log of an app-spawned private `tor` process |
| `fee` | chosen fee priority (a preference of the person, not of the wallet) |
| `fiat`, `fiat-favorites` | chosen quote currency (`off` disables) and pinned fiat codes |
| `price-cache` | cached last successful fiat quotes (`code\trate\tunix`, max 64 rows) |
| `theme` | chosen palette |
| `lang` | chosen UI language code (`en`, `es`, `fr`, `de`, `pt`, `ru`, `zh`, `ja`) |
| `local` | local Cuprate node auto-start preference (`on`/`off`) |
| `swaps`, `swap-save` | saved swap order metadata (`0600`, max 20 rows, no addresses) and opt-out flag |
| `contacts` | address book, one `<network>\t<name>\t<address>` row per contact, `0600` |
| `watch-<net>.xmrw`, `watch-<net>.pass` | auto-provisioned watch-only wallet copy and random password (`0600`) for `/watch` |
| `exports/` | CSV exports, encrypted `.xmrw` backups, and sealed `.keyimages` exports (`0600`) |
| `crash.log` | append-only panic log |
| `cuprate/` | local Cuprate node data (config is in `~/.config/xmrtui/cuprate.toml`, ban list in `~/.config/xmrtui/ban_list.txt`, child log in `~/.local/state/xmrtui/`) |

## Creating, restoring, opening

**Create** draws a fresh seed, saves the file, and shows the 25 words
once behind a modal gate: nothing in the app can navigate away from an
unbacked-up seed, and no file holds the words. With no daemon known yet
there is no tip, so the wallet records "start at the tip" and skips the
chain on first connect — nothing could have been paid to a wallet that
did not exist.

**Restore** takes words (or a hex pair) plus a starting point:

- a block height,
- a date `YYYY-MM-DD`, resolved against the daemon later and backed off
  by 720 blocks (~a day) so clock skew cannot start the scan late,
- a txid, resolved to that transaction's height,
- `0` to read the whole chain,
- blank, which uses the local restore index and otherwise refuses. A
  blank field must not silently start a week-long scan.

A restore refuses to overwrite an existing name: that file's outputs and
history belong to a different seed.

**Open** decrypts an existing file. The password is the only secret
involved, and it must be typed each time — see locking.

**Change password** (`/password`) asks for the current password, then the
new one twice. The current password is checked by decrypting the file
before anything is written, so a typo leaves the wallet openable exactly
as it was. The file is then rewritten under the new password with the
same save path as any other write, which re-derives the key from a fresh
salt. The old password stops working as soon as that write lands; the
open wallet keeps its keys, so no re-unlock is needed.

**Show the seed** (`/seed`) prints the 25 words the open wallet restores
from, after asking for the file password again: the words are the wallet
itself, so an unlocked session someone walked up to is not enough. A
wallet file stores keys, not words, so the card re-encodes the spend key;
the words it shows always restore this wallet without a passphrase, which
for a wallet created with a seed offset is not the phrase written down at
creation — that one only works alongside its passphrase. `c` copies the
words as one line (OSC52); the clipboard is a copy of the wallet, so the
status line reminds you to clear it, since that copy outlives the card.
Enter or esc puts the words away; neither locks the wallet.

**Backup** (`/backup [path]`, or `b` on the keys card) writes an explicit
copy of the encrypted wallet file. The file *is* the backup: keys, history
and labels are inside it, sealed under the file password, so a backup is a
byte-for-byte copy taken after a save. A bare `/backup` writes
`~/.xmrtui/exports/<name>-<unix>.xmrw`; the copy is created `0600` and
never overwrites an existing path. The keys card shows the outcome in the
card, `/backup` in the footer. Restoring is copying the file back into
`~/.xmrtui/wallets/` — under a different name if the original still
exists — and opening it with `/open`. A backup is only as good as its
password: there is no recovery without it.

**Key images** (`/key-images export [path]` and `/key-images import
<path>`, also `keyimages` / `key_images`) let a watch-only wallet on a
second machine account for spending without holding the private spend
key. A watch-only wallet cannot derive a coin's key image, so the
spending wallet exports the images it knows: a bare `/key-images export`
writes `~/.xmrtui/exports/key-images-<unix>.keyimages`, mode `0600`,
never overwriting an existing path. The file is xmrtui-specific and
sealed with ChaCha20-Poly1305 under the wallet's view secret key, so a
watch-only wallet with the same view key can decrypt it and a different
wallet cannot; a truncated or edited file fails the authentication tag.
Export refuses a watch-only wallet, whose images would only be
placeholders.

`/key-images import <path>` needs a connected node: it decrypts the file,
asks the daemon which images are spent (block or pool) and writes the
real key image and spent flag into each matching output, carrying any
freeze flag and coin name that had been attached to the watch-only
placeholder. Records are matched by `(txid, output index in
transaction)`, not list position, so scan order does not matter; images
for outputs this wallet has not seen are reported as unmatched. The
existing per-output key-image field already holds the value, so the
wallet file format gains no new section and older files still open. The
format is not `monero-wallet-cli`'s binary export.

Only one wallet is open per process. Locking or closing drops it entirely;
`/open [name]` while a wallet is open saves it, closes it, and opens the
picker for another file.

## Locking

`^L` or `/lock` closes the wallet without quitting: the file stays, the
keys are gone, and the unlock form returns with the same name filled in.
The password is not kept; unlocking derives the keys again from encrypted
keys on disk.

`w`, `^W`, `/close` or `esc` on the balance closes the wallet back to the
wallet list instead: the same keys and screen state are scrubbed, but no
unlock form is left up, so the next step is picking a wallet from the shelf
or typing `/`. From another pane `esc` returns to the balance first.

Auto-lock fires after five idle minutes by default. Idle is measured from
the last keystroke, click or paste, not the last repaint, so a screen
being redrawn is not input. `/set lock <seconds>` changes it,
`/set lock 0` turns it off.

A lock saves whatever the scan applied — if the wallet is not busy
scanning at that instant — then clears the activity list, the send form
and the event log, so a locked screen left untouched shows no address and
no balance.

## Scanning and the balance

The scanner reads blocks forward from the wallet's restore height and
applies every output it can recognise as belonging to the wallet,
including outputs to subaddresses.

- **Fetches**: 250 blocks per `get_blocks.bin` request, over 16
  connections, each with a 90-second request budget. A chunk that has not
  arrived in 60 seconds is abandoned and the scan continues with
  per-block JSON, so a node without the binary interface loses the
  download, not the sync. A node that offers only per-block JSON is still
  served by the same call, just slower.
- **Two phases**: the last 5,000 blocks are scanned first, so a fresh
  restore produces a recent balance in minutes; everything below is
  backfilled behind that window. Until the two regions meet, the wallet
  is *partial*.
- **Partial means provisional**: an unseen old output — or a spend of one
  — can still change the number, so the balance is reported as a bound
  and sends are refused. The MCP tool calls this `"partial": true`.
- **Batches carry an epoch**; a batch fetched before a `/rescan` or a
  widened subaddress range is dropped instead of applied to a moved
  cursor.
- **Saving happens on its own**: every 60 seconds and every 2,000 blocks
  of progress, plus `/save` and before exiting. A skipped save therefore
  costs at most a minute of rescanning.
- **Memory**: the allocator's arenas are capped at startup and trimmed
  once per batch, because a scan otherwise leaves hundreds of megabytes
  resident after it finishes.

`/rescan <height>` moves the cursor back and reads forward again. A date
(`/rescan 2026-11-28`) is resolved to a height by binary-searching block
headers over the daemon — the same lookup a restore uses — and starts one
day early so a payment on that local date is found whatever the machine's
UTC offset is. Outputs already found are kept — ingest de-duplicates by
one-time key — so a rescan costs time, not a balance. Block times are
filled in for history rows the scan already has but has not dated yet.

### Balances

- **total** — every output the wallet has seen and not spent.
- **unlocked** — outputs with 10 confirmations (Monero's spend lock).
  Only these can be spent; the send pane says which it is using.

Amounts are piconero (`u64`) everywhere in the core. XMR decimals exist
only at the edges: parsing a typed amount and formatting for display or
CSV. Formatting is exact, never a float. The send form additionally
accepts a fiat amount — `$50`, `€ 50`, `50 USD`, `10 us` — converted at the
quote the title shows (`Price::parse_amount` in `price.rs`); the field
previews the XMR it becomes and the review prints both numbers. The
request and donation cards accept the same fiat amounts against their
loaded quote. A fiat-looking amount with no quote loaded, or in a
different currency than the quote, is refused with the reason named.

## Sending

`/send [amount] [address] [from <source>]` is one payee; `/send +`
opens the batch form (one row per recipient, `^A` adds, `^D` removes,
`↑↓` walk rows). A batch is a single transaction: one fee, one change
output back to the source address. On the single-send form, `from`
accepts the same source syntax:

- empty, `all` or `auto` — the whole wallet (the default), change to the
  main address;
- `main`, `0` or `0/0` — outputs on the main address only, change to
  main;
- `3` (or `sub 3`) — account 0 subaddress 3 only, change back to sub 3;
- `1/12` — account 1 subaddress 12, change back to `1/12`.

The chosen source must be inside the scanned range. An explicit `from`
on the command line sets the source, and `/send` with a typed amount or
address but no `from` resets it to the whole wallet so an earlier source
does not linger silently. The send form shows the parsed source beside
the `from` field and refuses a malformed one before building.

The flow is build → review → sign:

1. Enter on the form builds and prices the transaction but does not sign
   it. The review shows the recipients, total, the fee the build
   actually reported, the source when one address was chosen, and the
   change returned (naming the source it goes back to).
2. Enter on the review signs **that exact build** and publishes it. The
   fee shown is the fee paid; it is not re-quoted between the two steps.

Guards:

- every address must parse at the UI edge; a typo gets no truncation
  fingerprint to lend it false confidence,
- every amount must be above zero; no address may appear twice,
- a partial wallet is refused (an unseen output could be the one spent),
- sending to the wallet's own main address, or to the chosen source
  address, is refused,
- with no source chosen, inputs come from the whole wallet and change
  returns to the main address; with a source chosen, only that address's
  outputs are spent (including explicit picks) and change returns there,
- only CLSAG inputs are spendable; outputs from before RingCT are
  reported as unspendable rather than failed obscurely.

Fee levels are `low`, `normal`, `elevated`, `priority`, priced by the
daemon's fee rates for the estimated transaction size. The choice lives
in `~/.xmrtui/fee` and survives restarts. Each send records the fee and
the signed bytes in the history entry, so the detail screen can show the
fee and `c` can copy the raw hex (or the hash, for a transaction this
wallet did not build). `o` opens the hash in an explorer for mainnet and
stagenet; testnet has none, and the key says so instead of guessing a
URL.

Ring size is 16. Addresses are echoed with their first and last eight
characters once parsed, and the copy toast repeats them.

### Sweep

`/sweep <address> [from <source>]` sends everything: every unlocked
output becomes an input, and the amount is whatever is left after the
fee. Because fee depends on the input count and the amount depends on
the fee, the build iterates until the two add to the inputs sum exactly —
no value is left as change.

- `from <source>` narrows the sweep and its zero-amount change output to
  one address using the same syntax as `/send` (`main`, `3`, `1/12`);
  without it, every unlocked output in the wallet is swept. A sweep
  without `from` resets any earlier source to the whole wallet.
- `/sweep <address> below 0.01` takes only outputs up to that size, which
  is how dust gets consolidated without emptying the wallet.
- `/sweep <address> tx <txid>` takes only the unspent, unlocked, unfrozen
  outputs created by that transaction (64 hex characters, optional `0x`
  prefix), optionally narrowed further by `from`. All outputs of that
  transaction go together so a split payment is still one sweep.
- Candidates are chosen oldest-first.
- `monero-wallet` refuses a transaction with one output and no change, so
  the sweep keeps a zero-amount change output (at the source's address);
  `amount + fee == inputs` still holds exactly.
- The fee must stay within a tenth of the quoted fee, or the sweep is
  refused rather than paying a surprise.
- Refused while the wallet is partial, and refused to the wallet's own
  main address or chosen source address.

### Coin control

`/outputs` lists every unspent output: amount, the block it landed in,
its name if it has one, which address it sits on, and whether it is
frozen or picked.

- `f` freezes or thaws the highlighted output. A frozen output is left
  out of automatic sends **and** sweeps until it is thawed. The flag is
  stored against the output's **key image**, not its position in the
  file: a rescan may renumber the outputs, but the coin is the same.
- `s` (or Enter) picks the highlighted output for the next send. Picks
  are session state, not wallet state: they say which coins fund *this*
  transaction and are not written to the file. A send funded by picked
  outputs uses exactly them — it never adds another output to cover the
  amount or fee, and refuses the review if they cannot pay.
- With nothing picked, sends select automatically as before, skipping
  frozen coins. If every unlocked output is frozen, the quote says so
  and names `f` rather than claiming there are no coins.
- `r` names the highlighted output, or clears its name with Enter on
  an empty line; esc leaves the stored name alone. The name is kept
  against the key image — like a freeze, it follows the coin through a
  rescan — and is written to the wallet file, so it is there after a
  restart. It is only a note-to-self: nothing about spending reads it.
- A freeze survives `/rescan` and a reopen; a pick does not survive a
  restart. Freezing a picked coin unpicks it, because a frozen coin
  cannot fund the send it was picked for.

## Receiving

The receive pane shows the main address plus any subaddresses, as text
and a QR code.

- `n` (or `/receive new`) issues the next subaddress on account 0 and
  remembers the cursor in the wallet file, so an index handed to one
  payer is never handed to another, even after a restart.
- `↑↓` / `/receive main` / `/receive <n>` walks what exists, including
  subaddresses a CLI wallet created before xmrtui ever ran.
- `a` (or `/request [amount]`) opens the request card: an amount field
  (XMR or a fiat amount like `$50` / `10 us`), the address it is for
  (`↑↓` walks the addresses), and the QR those two produce, redrawn as
  the number is typed. Enter sets the request and
  closes the card, esc cancels. An empty field on Enter clears it. The
  pane then shows a `request` row, the QR carries
  `monero:<address>?tx_amount=1.5`, and `c` copies that link instead of
  the bare address. Nothing is saved — a request is an invitation, not a
  holding — and the amount is masked under stealth like every other
  figure. A window too short for the code says so in the card; `c` still
  copies the link.
- `c` copies the address on screen via OSC52, so it works over SSH
  without a clipboard daemon.
- `r` names the address on screen in place: a `name sub 3:` bar opens
  at the bottom prefilled with the current name, typing edits it, Enter
  saves and esc leaves it as it was. No `/name` to type, and the keys
  that normally act on the pane are ordinary letters while the bar is
  open. `/name [text]` does the same from the command line, and a bare
  `/name` clears it. The name rides after the index everywhere the address is shown —
  `sub 3 rent` in the activity list, the receive header and holdings —
  because the index is what the chain and a receipt agree on, and the
  name is only a reminder of who was given it. Saved with the wallet at
  once: a rescan rebuilds the addresses but never their names.
- Payments are tagged with their `account/minor` in the activity list and
  counted per address in the holdings view.

Scanning covers minors 1..=200 on the main account and 0..=200 on the
other 49 accounts, wallet2's defaults. Registration derives one key pair
per subaddress and is deferred to the first scan, since opening a wallet
is not a reason to pay for it. Issuing an index past the covered range
widens the range and re-reads from the restore height, because a payment
to that address may already be on chain.

By default spends come out of the aggregate balance and change goes to
the main address. To spend from one address instead, set the send form's
`from` field or pass `from <source>` to `/send` or `/sweep` — `main`,
`N` for account 0 subaddress N, or `account/minor`. Only that address's
outputs are spent and change returns there, so a subaddress's remainder
does not leak into the main address.

A payment that arrives while the wallet is already at the tip announces
itself: the balance card flickers green for a second and a half, holds
`+0.250000 XMR received` under the balance for a few seconds, flashes
its row in the activity list, states the amount in the footer, plays
  a short cash-register ka-ching, and — on terminals that support it —
  raises a desktop notification via OSC 777, which is what reaches you
  when the window is unfocused. Outputs found during the initial scan
  or a rescan do not announce — that is history being read, not money
  arriving, and a restore that made a noise for every old payment would
  be unusable. `/set sound off` keeps the flash and the row and mutes
  both the sound and the notification;
`/sound` plays the cue on demand, which is the only way to hear it before
a payment decides to arrive.

A send that is broadcast plays a short descending tick instead of the
register: money leaving is not money arriving, and a cue that cannot be
told apart would be worse than none. It fires once, at broadcast — the
moment the transaction leaves — not when the review prices it, not on
failure, and not when the block later confirms it, since a chime minutes
later reads as an incoming payment. `/sound send` plays it for a listen.
The tick is synthesised at run time (two notes, 142 ms), so it adds no
asset to the binary.

The ka-ching is an Ogg Opus file compiled into the binary (48 kHz mono,
48 kbps, 7 KB), handed to whichever Opus-capable player the machine
already has (`paplay`, `pw-play`, `ffplay`, `mpv`); with none installed,
or on a machine with no audio device, the terminal bell stands in. A TUI
has no audio backend of its own, and a decoder plus mixer for one second
of sound would cost more than it is worth — the player decodes, the app
only writes the bytes to a temp file. `aplay` and macOS `afplay` cannot
read Ogg, which is the one place the bell is what you hear. The sample is
the royalty-free "Cha-Ching Sound Effect" from Royalty Free Sounds,
trimmed to the hit and normalised.

## Address book

Contacts are names for the addresses you pay, kept in
`~/.xmrtui/contacts` one tab-separated row per contact:
`<network>\t<name>\t<address>`, file mode `0600`. The network is part of
the row because a mainnet address in a stagenet form is money sent
nowhere, so the picker only offers this wallet's network.

- `/contact add <name> <address>` saves a contact. The address must parse
  for the current network at add time; the name may contain spaces, is
  unique per network regardless of case, and is capped at 40 characters.
- `/contact rm <name>` forgets one (aliases `remove`, `delete`).
- `/contact` (or `^O` on the send and receive panes) opens the picker:
  `↑↓` walks it, Enter copies the address and, on the send pane, fills
  the destination field (the current row of a batch form).

A malformed line in the file costs that row, not the list. Nothing is
sent anywhere when a contact is used: it is a convenience over pasting,
and the review screen still shows the real address and its fingerprint.

## Activity

The list holds one row per payment in or out: direction, amount, height,
the date in the computer's local timezone, confirmations against the
last known tip, and `sub n` for a subaddress payment. Confirmation counts include the block itself, and
read `unknown` when no tip has been read — an unread height is not zero
confirmations.

A payment that arrived in several outputs is still one row, and a spend
detected by the scan is one row carrying the *spending* transaction's
hash, with the change it returned and the fee it paid subtracted: the
amount is what the recipients were paid, and the fee is kept on the row
so it can be shown separately, exactly like a send recorded at
broadcast. Rows written by older builds recorded the fee inside the
amount — there was no fee field yet — and named the row after the
transaction that *funded* the spent output, one row per input. Those rows
are repaired as the wallet syncs: a few transactions per pass have their
fee fetched from the daemon and subtracted from the amount, and rows whose
hash is a funding transaction from an earlier block are rewritten from the
transaction that actually spent the coins, using the block they were seen
in. Per-input rows for one spend collapse to one payment. No rescan is
needed, and a row that already carries a spending hash is left alone. The date and hash are the transaction the row names, not the
payment that funded it. Change sent back to the wallet is
balance, not income, so it is stored as an output without an incoming
row of its own.

A send is written at height 0 when it is broadcast and reads `pending`
in place of a date: the tip it was built against is not the block that
mines it, so claiming a confirmation there would be a guess. The scan
completes the row — real height and block time — when it finds the
hash in a block, and the detail view says `pending — broadcast, waiting
for a block` until then. A transaction that is dropped and never mined
does not age into confirmations: once it has been gone from the chain and
the node's pool for a day (rows from before broadcast times were kept are
treated as already old), the row is removed and the inputs the chain still
reports unspent go back into the balance. A transaction that is only
briefly missing, is still in a pool, or that a node cannot answer about is
left pending. Its hex stays on the row until reconciliation decides. A row
is only ever removed while every input it spends is still unspent on the
chain: an input spent in a block or a pool means the money left, so the row
is kept — even when the daemon cannot find its hash — and a `/rescan` or the
funding-hash repair can name the transaction that spent it.

- **Sorting**: click a header to sort, click again to flip; `/sort
  [date|amount|fiat|address|direction] [asc|desc]` does the same from the
  prompt, and a bare `/sort` steps through the columns. `fiat` orders by
  worth, which is the same list as `amount` — every row is priced at one
  rate — but the arrow lands on the column that was clicked. `direction`
  groups incoming and outgoing (`in`, `out` and `in/out` are accepted), with
  the date ordering each group; the `±` header is its click target.
- **Notes**: `/note [text]` writes up to 200 characters on the selected
  transaction, stored in the wallet file keyed by txid. `/note` with no
  text clears it. Rescans and reopenings find it again.
- **Filtering**: `/find [text]` narrows to rows whose hash, label,
  address, height, amount or note contains the text. The card reads
  `3 of 40` so a filter never looks like a lost history. A bare `/find`
  or esc restores the whole list. Filtering is a view, not a change.
- **Export**: `/export [path]` writes the list as CSV — direction,
  amount_xmr, fee_xmr, height, RFC 3339 UTC time, txid, subaddress, note.
  A bare `/export` writes `~/.xmrtui/exports/history-<unix>.csv` with
  mode `0600`. An existing path is refused, never replaced. Fields are
  quoted only when RFC 4180 requires it, and an unknown fee, time or
  height is an empty field, not a zero — a pending send has none of the
  three.

### Proofs

A transaction this wallet built keeps its per-transaction secret key,
keyed by txid in the wallet file. The detail screen shows it, and `p`
copies what a recipient needs to check the payment: `<txid> <tx key>
<address>` for a single-recipient send, or the first two for a batch,
where each recipient's address belongs on its own line. The key is only
ever the sender's: an incoming payment has none, and a wallet restored
from seed cannot recover keys for sends it did not build here.

`/check <txid> <tx key> <address>` is the other side. It asks the node
for the transaction, derives each output's shared secret from the key
and the address, recognizes the outputs the address can spend, decrypts
their amounts and checks each one against the chain's Pedersen
commitment. The answer is the amount that address was paid and its
confirmation count; a key that does not open any output to that address
is refused rather than reported as zero. A transaction still in the
mempool checks as unconfirmed. The address may be a subaddress; a
paid-to-main-address proof and a paid-to-subaddress proof are different
checks even when the same wallet owns both.

Transaction proofs (`get_tx_proof`) and reserve proofs are not
implemented: `monero-wallet` exposes no API for them, and a reimplementation
would be a second cryptosystem to audit. The tx key is the proof this app
makes and checks.

## Price display

`/fiat <code>` (or `/set fiat <code>`) puts `1 XMR ≈ $123.40` in the
title bar, and the same rate under the hero balance (`14.4831 XMR` over
`≈ $1,787.27`). Any of the currencies CoinGecko quotes is accepted, by
code in any case or by name — `/fiat CAD`, `/fiat cad` and
`/fiat Canadian dollar` all pick the Canadian dollar, and the toast says
which one. The dollar family is not all `$`: CAD prints `CA$`, AUD `A$`,
and a currency with no sign of its own prints its code (`CHF 123.40`),
because a Canadian rate under a bare `$` is a wrong number with a
confident sign in front of it. Bare `/fiat` opens the list of currencies
instead: every one the app can quote, each with the prefix it will
actually print (`CA$1,234.56`) so the choice is visible before it is
made. The list opens at the top, on USD — the row most visits are for,
and what Enter means by default — and marks the currency in use with a
`•` while the highlight moves. `↑↓`, `pgup`/`pgdn` and `home`/`end` walk
it, Enter quotes the highlighted one and `esc` closes without changing
anything. Nothing is fetched while walking: Enter is the only key that
polls.

Typing narrows the list instead of acting on it: `cad`, `canadian` and
even `CA$` all leave the Canadian dollar, and the first `esc` clears what
was typed rather than closing the card. `^s` reorders the same rows from
the ordered list to code A–Z, keeping the highlight on the currency it was
on — a sort is not a re-selection — and says which order is showing in the
hint. Both `pin` and `sort` in that hint are clickable, so the mouse can
do what the keys do. The `☆` beside a row is a pin button too: clicking it
pins or unpins that currency without quoting it or closing the list, so a
currency found by typing is one click from pinned.

`^p` pins the highlighted currency under the dollar, `★` marks it, and
`^p` again unpins it. Plain `p` works too once the search cannot use it —
typing `canadian` then `p` pins CAD instead of searching for `canadianp`,
while `php` and `pkr` still take the `p` they need. `s` sorts the same
way: the chords always work, and the hint names the plain key at the
moment it would act. The bottom bar is the list's while it is open —
`type filter`, `enter quote`, and `p`/`s` once they act — rather than the
dashboard's keys, which the card has taken over. Pins are listed in
the order they were made and are remembered in
`~/.xmrtui/fiat-favorites`, one code per line, so the two or
three currencies someone actually quotes are at the top of the list from
the first frame instead of fifty rows down.
Every activity row is priced from that same quote too, in a `fiat`
column: `CA$144.32` beside the amount, with no `≈` and no age, since the
card head and the title bar already describe the quote. The column takes
the place of the clipped hash where the card is wide enough to hold it —
a truncated hash only confirms a row already picked, while the worth of a
payment is what the list is scanned for, and the full hash stays in the
detail view and behind `c`. Narrow cards keep amount, date and address
and drop the column rather than print a number cut to `CA$1,2…`.

Title, hero and rows are priced from one quote, so they cannot disagree.
A zero balance gets no worth line: `0 XMR` already says it. USD is the default;
`/fiat off` stops the requests entirely, since a price API learns who
is asking. The setting is a preference, so it also works on the welcome
screen before a wallet is open, and it is remembered in `~/.xmrtui/fiat`
(`off` included) across restarts.

The quote comes from CoinGecko every five minutes, and once immediately
when the setting changes rather than at the next round. If CoinGecko
fails, XMR/USD and XMR/EUR fall back to Kraken's public ticker so a rate
limit or outage does not blank the title. One background worker handles
the title, the send form and swap lookups, so they share one HTTP client
and an in-process quote cache (60 seconds) instead of each building a
fresh TLS connection. The last successful rate for each
currency is also kept in `~/.xmrtui/price-cache` (public numbers and
timestamps only), so the next launch or a currency switch paints the last
known quote at once and refreshes it in the background. If the API cannot
be reached nothing changes — the last quote stays, and once it is older
than 15 minutes both labels say how old it is — a balance priced with an
hour-old rate is a guess, and the number alone does not admit it. A failed
refresh retries after 15s, then 30s, 60s, 120s, 240s and finally the
normal five-minute poll, so a transient error recovers quickly without
hammering a rate-limited API. A price is a display figure; it is never
used to size a send, and a wrong one cannot move funds.

Activity rows are priced at their block time from one historical range
request per currency, cached in memory while the app runs. CoinGecko's
public endpoint only serves the past 365 days, so the request asks for
that window; older USD/EUR rows fall back to Kraken's daily candles, and
rows neither source can cover stay blank rather than retrying a range
that will always be refused.

`f` turns the quote off and on with one key, without touching the file:
the request stops for this session, and pressing it again returns to the
same currency. `/fiat off` is the version that sticks.

## Stealth mode

`s` (or `/stealth on`) hides every amount, balance and address on screen.
The hero reads `•••• XMR` with no worth line, the address card and the
activity list's addresses become `••••`, row amounts are masked, the fiat
column disappears, and the receive pane hides both the address and its QR
(a camera defeats a mask aimed at a person), along with any amount it is
asking for. Copying still copies the real address and nothing about the
wallet changes: it is the picture that
is private, for a screen share, a photograph or a queue at a counter.

The mask is bullets rather than a same-width scramble, so it cannot leak
how many digits a balance has, and the quote in the title bar stays — a
rate is public, a holding is not. It is session state and never saved: a
wallet that looked empty after a restart would be a support ticket, not a
feature. `/stealth` with no argument reports the state instead of
flipping it, and the send form keeps its amounts, because a payment you
cannot read is one you cannot check.

## Swaps

`/swap` is an instant exchange with a choice of rails. The default is
the CypherGoat aggregator, which quotes several exchanges and shows each
one's identity-verification level: 0 says the provider does not routinely
ask for ID, 1 that it asks infrequently, 2 that it may ask. That is a risk
rating, not a promise — any provider can still ask where its policy or
the law requires. The second rail, GhostSwap, is the direct
counterparty: there is no provider ranking (it is the only counterparty,
and its level is always `may ask`) and it holds the deposit itself while
a swap runs — the opposite custody story to the aggregator, which holds
nothing. `/set swap cyphergoat|ghostswap` picks the rail for new quotes
(memory only; nothing about the choice is saved), and `g` on `/swap`
toggles it while the pane is idle rather than typing in a form field.
Switching rails drops any quote on screen, since rates are not
comparable across services. A trade, once created, is always refreshed
from the service that created it, whatever rail is selected now.
The flow is:

1. **Quote** — pick sell/buy tickers and an amount; the pane lists
   providers and the best rate. Read-only. When the coin being sold is
   XMR, the amount field takes fiat too — `$50` — converted at the quote
   the title shows and previewed as the XMR it becomes (`= 0.5 XMR`);
   selling any other coin, a fiat amount is refused naming the reason,
   since the only feed here is XMR/fiat.
2. **Create** — returns a deposit address and the exact amount to send.
   The trade only advances once funds arrive there.
3. **Fund** — pay the deposit address. For an XMR-funded swap the TUI
   fills the deposit address and amount into the send form, so the money
   still leaves through a normal send review; for any other ticker the
   address is paid from wherever that coin lives, and the trade card
   shows a QR of it for a phone wallet to scan.

A quote carries the pair's minimum, so an amount below it is refused on
the form — with the number that would pass — instead of being sent and
answered with a `400` whose body names no reason. `r` asks for a fresh
quote without creating anything, and editing the amount after a quote
makes Enter quote again rather than order the old number. A refusal that
does get through from the service names the order it was about
(pair, amount, exchange), never the payout address.

The trade card names the exchange holding the swap and colours its state:
a dot while the deposit is owed, a spinner while the provider is
confirming or sending, a tick when finished, a cross when it failed or
halted. A closed trade keeps its id and deposit address for the record —
support asks for both — but drops the code and the "send exactly" line:
an address that no longer wants money must not be offered as one to
scan.

Ticker networks are the chain ids CypherGoat uses: `btc`, `xmr`, `eth`,
`trx` and the rest of the long tail ride their own ticker, while the two
coins with many networks pick the one people mean — `usdt` on `tron`,
`usdc` on `eth`. The mapping lives in core so the TUI and MCP cannot
disagree.

CypherGoat adds no fee of its own and holds no funds: the exchange named
in the quote is the one that gets the deposit, and `xmrtui` earns a
referral commission out of CypherGoat's partner cut. In addition,
**XMR-funded swaps** (XMR → other assets) add a transparent **2% dev fee**
on top of the swap deposit amount, included as a second output in the same
Monero transaction (to `836BwJVgtqrPQ5d78vc3aRGoPR3pgashrL5H9AeX6r64gTtQSQprjKrZ2zzkQX49JWCnJMCrMK2zoHpryS472TgGNShet21`)
and shown on both the quote and Send Review screens so the exchange still
receives the exact quoted deposit.

GhostSwap is different in kind: it is the counterparty, so it does hold
the deposit during the swap, and its quoted rate is already net of the
network fee (the gross `amountTo` is never what is displayed). The
partner commission — 35% of GhostSwap's own 0.7% service fee — is paid
out of that fee at account level, decided by the partner credentials
alone: the GhostSwap API has no per-request referral parameter, so
there is nothing extra to send and the user's rate is the normal one.
Because the service is the counterparty, a swap can also land in states
the aggregator never produces: `hold` (held for review — poll slower and
contact GhostSwap support; it is not terminal) and `overdue` (the float
deposit window closed with no deposit; terminal).

The API key is a credential, so it is read at run time instead of being
compiled in: set `CYPHERGOAT_API_KEY`, or leave it in the `.env` at the
directory the binary is launched from — `cargo run` picks that up
without an export line, and only the swap credential variables are read
from the file (the CypherGoat key, plus `GHOSTSWAP_PUBLIC_KEY` and
`GHOSTSWAP_SECRET` for the GhostSwap rail).
When both exist the file wins, so a placeholder sitting in the
environment cannot shadow the key a checkout is configured with.
`/set key` refuses on purpose and says where the key belongs. Without
one, the pane says so instead of quoting. The MCP server reads the same
variable, so both surfaces are configured once.

A build can also route swaps through a relay instead of holding a key:
set `XMRTUI_RELAY` to its base URL. On that path the client has no key and
sends no affiliate or source — the relay owns both and sets the referral
on the swap it creates. `XMRTUI_RELAY=direct` (or `off`) forces a direct
connection, which is how a build with a relay compiled in
(`RELAY_DEFAULT`, as released builds have) is overridden. Both routes take
the same Tor proxy and the same payout handling; only the host and the
credential change.

The `receive to` field pays the wallet's own address when it is left
empty on an XMR payout. It borrows the receive pane's selection, so `↑↓`
walks main and the subaddresses, `^N` issues a new one without leaving the
swap, `^R` names it, and `^A` switches the field between that name and
the address itself. Typing an address replaces the wallet's choice. Paying
another coin needs an address this wallet cannot derive, so the field
stays empty there and the swap refuses to start without one.

After a swap is created the pane tracks it: `enter` refetches the status
from the service that created it and the trade line follows it until the
exchange is done. The trade card shows the deposit address in full, a `you get` line
with the quoted payout, and a QR of the deposit — the chain's own URI
with the amount where the chain has one (`bitcoin:…?amount=`,
`monero:…?tx_amount=`, `ethereum:…?value=` in wei), and the bare address
where it does not: a token transfer needs the contract and the token's
decimals, and a guessed URI sends the wrong thing to the right address.
`c` copies the deposit address; on a live trade it works even while a
form field has the cursor (the payout field keeps the letter, because `c`
is part of an address), and a newly created trade takes the cursor out of
the form until Tab takes it back.

Fiat figures on the swap pane come from the same XMR quote as the title
bar, so only the XMR leg is priced — what leaves on an XMR-funded swap,
the payout (best rate and every provider row) when XMR is bought. A pair
with no XMR on either side shows no fiat rather than a cross-rate nobody
quoted; with `/fiat off` or no quote, no `≈` appears anywhere.

## Daemons and networks

The wallet speaks Monero's daemon RPC (JSON and binary block fetch). It
does not embed consensus rules apart from what `monero-wallet` needs to
scan and build.

- **Node picker**: a hardcoded, curated list (Feather's clearnet
  operators, trimmed to ones with a reputation), 18 entries across
  mainnet, stagenet and testnet. Hardcoded on purpose: a live crawl can
  change under the user, and monero.fail itself warns that
  chain-analysis nodes can sit in its dump. Four mainnet rows are
  `.onion` operators checked through Tor before being listed
  (`stormycloud-tor`, `unredacted-tor`, `monero.one-us`, `monero.one-eu`)
  and need `/set tor on` or `only`; the Node pane marks them `tor`.
  Any other onion is typed (`/connect <name>.onion:18081`). No i2p.
  The pane lists every network at once: the open network's rows first,
  then the others under a `net` tag (`main`, `stage`, `test`). Enter on
  a row from another network switches to it and dials, because its port
  and keys belong to that chain; with a wallet open the pick is refused
  (`lock the wallet to switch`) rather than quietly connecting the wrong
  network. `n` filters the list to one network at a time (`every
  network`, `mainnet`, `stagenet`, `testnet`, and round again); the card
  title says which one is showing, and the `local` row disappears while
  the filter is on another network than the open one, because that child
  only runs on the open network.
- `/connect <label|url|local>` (alias `/node`) picks one, or takes any
  `http://host:port`. Connecting runs `get_info`, which is the latency
  test. A node that answers is remembered in `~/.xmrtui/node` under the
  network it was dialled on, and the next unlock connects to it before
  the first scan, so a local node is not re-picked every launch. A saved
  node that is down is reported by that connect; it is never swapped for
  a public node behind the person's back.
  A node started with `--rpc-login user:pass` (or behind a reverse proxy
  asking for Basic auth) is typed as `/connect http://user:pass@host:18081`.
  The `user:pass@` is taken out before the URL is shown, toasted, or saved
  to `~/.xmrtui/node`, and the pair is kept per `host:port` in
  `~/.xmrtui/node-auth` (mode 0600). Every request the app makes — the
  transport's sync calls, date and transaction-height lookups, pool checks
  and mining — answers the node's Digest or Basic challenge, so an
  `.onion` node keeps its login through the Tor bridge too. A 401 on
  connect reports that the node wants a login instead of looking like a
  dead node; a password with `:`, `@` or `/` may be typed raw for `:` and
  `@` and percent-encoded for `/`. In the Node pane, `a` opens an Add node
  card with separate host/URL, username and password fields, so the login
  is not typed into the URL; the login is optional, a password needs a
  username, and enter stores the pair and dials the host.
- **Failover**: a node that dies mid-session is replaced automatically.
  When its 30-second tip check fails, the next curated node for the same
  network is dialled and its tip read before the switch; the replacement
  is announced (`failed over to <url>, tip N`) and remembered in
  `~/.xmrtui/node`. Candidates are ranked from the last `r` probe — a node
  that answered first (fastest first), then unmeasured, then failed probes
  — and at most three are tried (5s for clearnet, 30s for an `.onion`).
  `.onion` rows are skipped while Tor is off, and local addresses are
  neither left nor chosen: a local node has its own lifecycle and privacy.
  One failover runs per outage, so a dead list is not re-dialled every 30
  seconds. `/set failover off` reports a dead node instead of replacing
  it. This never runs at unlock: a saved node that is down is still
  reported by that connect, not silently swapped for a public one.
- `/network mainnet|stagenet|testnet` switches; bare `/network` opens a
  picker. The address encoding and the node list follow.
- **Tor**: `/tor off|on|only` (`/set tor ...` still works; persisted in
  `~/.xmrtui/tor`). A bare `/tor` names the mode and checks that the
  SOCKS port answers. A `.onion` daemon is reachable with `on` or `only`: the client cannot
  speak SOCKS itself, so a loopback bridge is opened for that daemon's
  `host:port` and every request is tunnelled through the proxy at
  `XMRTUI_TOR_SOCKS` (default `127.0.0.1:9050`). `only` also refuses a
  clearnet daemon, because dialling one directly is the leak Tor was
  turned on to avoid; loopback is exempt since a local node never leaves
  the machine. Quotes and swaps take the same proxy, so `only` does not
  leak them either. Tor is not embedded, but turning the mode on starts
  one when nothing answers on the SOCKS port: `systemctl --user start
  tor`, then `systemctl start tor`, then a private `tor` with its state
  under `~/.local/share/xmrtui/tor` (empty config, log at
  `~/.xmrtui/tor.log`). A saved mode does the same at launch, so an onion
  daemon that worked last session is not dead for the first seconds of
  this one; a proxy that already answers makes that launch silent. The
  pid of a proxy this app spawned is written to `~/.xmrtui/tor.pid`, so
  `/tor off` can end exactly that process (checked against the app's data
  directory first) while a system Tor or Tor Browser's `9150` — left
  listening through `XMRTUI_TOR_SOCKS` — is left alone. A proxy that is
  not listening is reported as `tor not running` in the Node pane and on
  the rows it broke, rather than as a `connection refused` that looks
  like the node's fault. Onion daemons are plain `http`;
  `https://…onion` is refused.
  The Node pane shows the mode in force, the SOCKS endpoint, and — for a
  Tor this app started — the bootstrap reading from its log
  (`bootstrapping 45% (loading_descriptors)`), which is the difference
  between a proxy that is up and one that has circuits; an onion
  connection is labelled `via tor` there and in the balance header.
- **Node health**: `r` in the Node pane asks every listed node — every
  network's included — for its height, all at once, and fills a `probe` column with the time it took
  and the height it reported (`842ms · 3,817,846`); a refusal or timeout
  is shown in the row instead of a number. An onion row waits longer
  (30s, against 8s for clearnet) because the first dial after Tor starts
  has to build a circuit and a cold one can take 16s or more. Probe
  results are keyed by
  URL, so switching network leaves stale answers unused rather than
  pairing them with the wrong host. It works while locked too — picking
  a fast node is a reason to open the picker before a wallet exists.
- **Local node**: the `local` row runs Cuprate from the same binary. The
  TUI re-executes itself as the node child; `/connect local` dials it
  immediately. Local is the preferred node once its chain exists on disk:
  every unlock starts it and switches when its tip catches up, behind the
  remote that is already scanning, and the node that last answered — local
  or remote — is the one restored. A machine that has never run it stays
  remote-only, because starting a 200–300 GB mainnet sync is a choice, not
  a default. That choice lives in `~/.xmrtui/local`: `/set local off`
  turns the auto-start off again (a manual start still works), `/set local
  on` turns it back on and starts the node now when a wallet is open, `x`
  on `/local` declines it for the session, and `--local-node` /
  `--no-local-node` force it either way for one run. While unlocked, the
  title bar and the balance header name the node serving the wallet beside
  the sync state (`local` when Cuprate is the one); the `/nodes` picker
  has the full host and probe. `cuprated` is linked in, so every build is
  AGPL-3.0.
  `/local` is the pane for it: state, a bar and the child's height against
  the wallet's tip, sync rate, database size, tx pool, version, how long
  it has been up, where its chain and log live, and the RPC error when a
  read gives no height — a row cannot hold that, and a start that never
  answers has to say why rather than keep saying `starting`. The peer
  count reads `peers unknown`: cuprated's `get_info` returns placeholder
  connection counters, and a zero it did not measure would read as a node
  with no peers. Its `status` command and the log tail have the real
  connections.   `enter` there starts it (or dials it if it is already up),
  `x` stops it, and `o` opens its settings. `s` installs the node as a
  background user service (systemd on Linux, `launchd` on macOS, Task
  Scheduler on Windows) and reports it once installed, and the pane's
  `service` row holds the live state — not installed, running, enabled
  but stopped — refreshed every few seconds while the pane is open.
  `/service install` puts the same node under that user service — same binary, config,
  data directory and RPC port, enabled and started for the user, running
  after the TUI exits and at login; a bare `/service` reports whether it
  is installed, enabled and active, and `/service remove` stops, disables
  and deletes the unit but keeps the chain. A running service is dialled,
  not owned, and the pane reports it the same way it reports a child: the
  same `get_info` poll fills the state, height, rate, size, tx pool and
  version, and the steps below come from cuprated's own tracing files
  because the unit's stdout belongs to the journal. Only `x` is a child's:
  a unit is stopped with `systemctl --user stop`, since it would come back
  at the next login. Installing refuses while a
  node already answers on the RPC port (stop the child with `x` first),
  and a later start dials a running service rather than spawning a child
  that could not bind the port.
  The node belongs to the app, not to the wallet: locking, unlocking, or
  connecting this wallet to a remote daemon leaves it syncing, and only
  `x`, a `/network` switch to another chain, or leaving the TUI stops it
  (a service outlives all three).
  That is why a restart resumes from the chain on disk instead of
  bootstrapping again: the child is never killed as a side effect of
  wallet state.

  `/miner` is the other half of running your own node: solo mining
  against the connected daemon. Ordinarily the daemon builds the
  template (`get_block_template` with `reserve_size` 60), but
  cuprated's handler there is still an upstream `todo!()` — it
  answers a bare HTTP 500, and rejects any non-primary address first
  — so when that call is refused the template is built here instead,
  from `get_miner_data` (height, previous hash, difficulty, the
  transaction backlog with each fee) plus one header lookup for the
  RandomX seed: the coinbase pays the base reward plus the fitting
  backlog fees to the wallet's primary address, and `submit_block`
  (implemented on both nodes) takes either template. Mining always
  pays the primary address, never a receive-pane subaddress. One
  RandomX worker thread per nonce stream hashes the
  `blockhashing_blob` — seed key from the template, dataset built once
  per epoch and shared — until a digest drops under
  `2^256 / difficulty`, and the finished `blocktemplate_blob` goes
  back through `submit_block`. When the tip moves the template is
  replaced and the run continues onto the next height; only Enter
  (to stop), locking the wallet, or quitting the TUI ends it, and
  leaving the pane keeps mining. `/miner 4` sets the thread count
  (default: every core but two, so the node and UI stay schedulable).
  The pane shows the phase, live workers and per-thread rate, the
  template's height, difficulty and reward, seed height/hash,
  previous hash and reserve offset, hashes for this template and
  the run total, expected wait at the measured rate, elapsed and
  template times, templates tried, blocks found or refused, and the
  last accepted block. Template refusals (with the HTTP status and a
  snippet of the daemon's body), dataset or worker failures, and
  rejected submissions are reported in the pane, the footer, and
  `/debug` — never as silence. A public node that refuses the
  mining RPCs says so there: mine against your own node (`/local`
  or `/service`) and the reward lands in the primary address like
  any other coinbase.
  Below the numbers the pane tails the child's own log, because
  cuprated reports the interesting steps — peers, the syncer, cache
  initialisation, block downloads, a failed launch — only as text. The
  pane reads `get_info` from the child's own REST RPC (`GET {url}/get_info`,
  where `height` is the tip plus one and `target_height` is 0 at the
  head), and calls it `stalled` only when a measured scan rate says the
  height has not moved for at least a second, not merely because the tip
  did not advance between two polls.
  `o` lists **every** key in `~/.config/xmrtui/cuprate.toml` (dotted
  paths like `storage.fast_sync`; `network` and the data directories are
  managed by xmrtui and are not offered). It edits the value in place
  through `toml_edit`, so the documented comments around it survive, and
  the file itself is created from cuprated's own documented config, so an
  option this UI does not know is still one line away. Values apply on
  the next start.
  The transport is patched, not reimplemented: cuprated answers a
  JSON-RPC *batch* with a plain-text 400, and `monero-daemon-rpc`'s
  connect probe sends exactly that, so the stock client called a working
  node invalid. `vendor/monero-simple-request-rpc` (0.1.0, MIT, patched
  through `[patch.crates-io]`) answers that one probe as "batches
  unsupported" and otherwise behaves as released. A second quirk is
  patched there too: cuprated's JSON routes require
  `Content-Type: application/json` and return 415 without it, which broke
  block 0 (fetched by JSON before the bulk path) and the per-block
  fallback. The header is now set on every non-`.bin` request; the
  binary epee routes are untouched.
  Logs are bounded at launch: the child's stdout log in
  `~/.local/state/xmrtui/` rotates to a single `.1` at 8 MiB, and
  cuprated's own log directory is pruned oldest-first to 256 MiB (a
  debug-level fast sync once wrote 3.9 GB in a day).
  Use `--local-node` on stagenet first: mainnet is ~200-300 GB, with no
  pruning or monerod import in the current Cuprate preview. A full
  mainnet sync was verified end to end on disk at the chain tip (headers
  from genesis, full block bodies present, `synchronized: true`), and the
  wallet backfills through the node at ~300-2,300 blocks/s depending on
  height, so a from-zero mainnet rescan is hours, not days.

All daemon I/O runs on the shared Tokio runtime; no await is ever held
under the wallet lock, so a slow node cannot wedge the UI.

## Terminal UI

Eight panes, each with a number on the top tab row: **1 Wallet**,
**2 Send**, **3 Receive**, **4 Swap**, **5 Outputs**, **6 Node**,
**7 Local**, **8 Miner**. Press the number to open its pane. A pane also
opens by its command (`/send`, `/receive`, `/swap`, `/outputs`,
`/connect`, `/local`, `/miner`) or by picking it in the palette: `/`
opens it, typing filters it, and `esc` returns to the balance. The debug
console (`/debug`) is another screen, not part of that cycle.

The tab row hides itself when the window is too narrow for all eight
tabs. The numbers still work, and `/` still lists every pane. No tab is
cut off. A non-English name can be wider than the English one, so the
row hides later in a language with long words.

| Key | Action |
| --- | --- |
| `/` | command palette (also `?`) |
| `1`–`8` | open the pane with that tab number |
| `tab` / `shift-tab` | next / previous field |
| `↑↓`, `pgup`/`pgdn` | move selection, page |
| `enter` | act on selection, or build the form |
| `esc` | back to the balance; from the balance, close to the wallet list |
| `c` | copy the address or hash on screen |
| `^L` | lock now |
| `w` / `^W` | close to the wallet list |
| `^A` / `^D` | add / remove a row in the batch send form |
| `n` | new receive address |
| `a` | amount to request on the receive pane; add a custom node (Node pane) |
| `r` | name the address on screen (Receive pane); re-test nodes (Node pane) |
| `f` | fiat quote on / off |
| `s` | stealth: hide amounts, balances and addresses |
| `q` / `^C` | quit (saves first) |
| `?` | help |
| mouse | click to select, again to open, wheel to scroll |

20 palettes are built in (`/theme <name>`, or `/theme` for a live
picker). The choice is stored in `~/.xmrtui/theme`.

The interface speaks eight languages: English, Spanish, French, German,
Portuguese, Russian, Chinese and Japanese. `/lang` opens a live picker
and `/lang <code>` sets one (for example `/lang de`). The panes, the tab
row, the pickers, the help card and the common messages change. A wrong
code gets the list of codes in the error. The choice is saved to
`~/.xmrtui/lang` and loaded on the next launch.

The debug pane (`/debug`, `/debug clear`) is an event log for this
session only: locking clears it, because every line may name an address.

### Commands

| Command | Effect |
| --- | --- |
| `/create`, `/restore`, `/open [name]` | get into a wallet; `/open` also switches while one is open |
| `/rm <name>` | delete a wallet file (asks for its file password; alias `/delete`) |
| `/rename <old> <new>` | rename a wallet file (asks for its file password) |
| `/lang [code]` | UI language: `en`, `es`, `fr`, `de`, `pt`, `ru`, `zh`, `ja`; bare for a picker (alias `/language`) |
| `/send [amount] [address] [from <source>]` | one payment; `/send +` for several |
| `/sweep <address> [below <xmr>] [tx <txid>] [from <source>]` | empty the wallet or one source, small outputs, or one transaction's outputs |
| `/outputs` | coins: name one, freeze one, pick the ones a send spends (alias `/coins`) |
| `/account [N\|new <label>\|name <label>\|delete [N]]` | accounts: switch, create, label, or delete (aliases `/acct`, `/accounts`) |
| `/check <txid> <tx key> <address>` | verify a payment proof against the chain |
| `/receive [new\|main\|N]` | show or mint an address |
| `/request [amount]` | request card: amount + address + QR (`a`; empty clears) |
| `/swap` | instant exchange |
| `/donate [amount]` | tip the project: amount + address + QR; enter reviews a normal send (alias `/tip`) |
| `/connect [label\|url\|local]` | pick a daemon (aliases `/node`, `/nodes`); `user:pass@` in the URL logs in |
| `/local` | the Cuprate node this app runs: state, height, rpc, chain and log paths (alias `/cuprate`) |
| `/service [install\|remove\|status]` | run the local node as a background user service (Linux systemd, macOS launchd, Windows Task Scheduler; alias `/svc`) |
| `/watch [status\|enable [mins]\|disable]` | one-command watch-only background sync & desktop payment notifications (Linux/macOS/Windows) |
| `/miner [threads\|pool [addr]\|solo]` | solo-mine or Stratum pool-mine to the primary address: enter starts/stops (alias `/mine`) |
| `/network [mainnet\|stagenet\|testnet]` | network; bare opens the picker |
| `/theme [name]` | pick or set the palette (alias `/themes`) |
| `/fee [low\|normal\|elevated\|priority]` | next send's priority; bare opens the picker |
| `/sort [date\|amount\|fiat\|address\|direction] [asc\|desc]` | activity order |
| `/note [text]` | note on the selected payment (bare clears) |
| `/find [text]` | filter activity (bare clears) |
| `/name [text]` | name the address on screen (bare clears) |
| `/export [path]` | activity as CSV |
| `/backup [path]` | encrypted wallet copy (bare: `~/.xmrtui/exports/`) |
| `/key-images export [path]` / `/key-images import <path>` | move key images between a spending wallet and a watch-only one (aliases `/keyimages`, `/key_images`) |
| `/contact [add <name> <address>\|rm <name>\|list]` | address book; bare opens the picker (`^O` on send/receive; alias `/contacts`) |
| `/fiat [code\|off]` | quote currency (bare opens the list; type to filter, `^s` sorts, `^p` pins) |
| `/stealth [on\|off]` | hide amounts, balances and addresses (`s`) |
| `/set theme\|fiat\|lock\|sound\|tor\|local\|swap\|swap-save\|failover <value>` | settings (see below) |
| `/sound` | play a payment cue now (`/sound send` for the send tick) |
| `/keys` | export private view and spend key hex (aliases `/viewkey`, `/spendkey`) |
| `/seed` | show the 25 words again (asks for the file password) |
| `/password` | re-encrypt the wallet file under a new password |
| `/lock` | drop the keys, keep the file |
| `/close` | drop the wallet and return to the wallet list (`w` / `^W`) |
| `/save` | write the wallet now |
| `/rescan <height\|YYYY-MM-DD>` | re-read the chain from a height or a date |
| `/copy` | copy the address on screen |
| `/debug [clear]` | session event log |
| `/exit` | save and leave (aliases `/quit`, `/q`) |

`/set` keys: `theme`, `fiat` (any quoted code, or `off`), `lock` (seconds
idle, 0 = off), `sound` (`on`/`off`, the cues that ring when a payment
lands or a send leaves), `tor` (`off`, `on` or `only`; see Daemons),
`local` (`on`/`off`, whether to auto-start the local Cuprate node),
`swap` (`cyphergoat` or `ghostswap`; see Swaps),
`swap-save` (`on`/`off`, whether to save local swap order metadata to `~/.xmrtui/swaps`),
and `failover` (`on`/`off`, session-only: whether
a node that dies mid-session is replaced by the next curated one; see
Daemons). There is no `key`: the CypherGoat key comes
from `CYPHERGOAT_API_KEY` in the process environment, or from `XMRTUI_RELAY` pointing
at a relay (see Swaps), and `/set key` explains that instead of accepting
one.

## Donations

`/donate [amount]` (or `/tip`) opens a card with the project's mainnet
address, an amount to type (XMR or fiat, e.g. `$50` or `10 us`), and a
QR of the two — so a tip does not depend on typing 95 characters
correctly. A fiat amount converts at the loaded quote (fetching one when
needed) and previews the XMR it becomes. Enter hands the address and the
amount to the normal send form and quotes it; the review's Enter is
still what signs and broadcasts, so a tip is seen before it is paid.
`^c` copies the fixed address. The destination is fixed: the card cannot
be pointed at another address, and the amount is still the wallet's to
refuse (bad amount, provisional balance, not enough funds). The card
opens on the welcome screen for reading or scanning, but paying from it
needs an unlocked wallet.

```
869qCzHTLkJEX4Q9B1KK8sdFroX1FQt1hWgojzVjSsAwDFrESZox3DeCGDNwcQTtR74jwawfAkKYh3WzHLPXT8C93XCtos6
```

The address is mainnet-only; test-network funds would pay nobody. It is
compiled in rather than configured, so the card cannot point somewhere a
user did not choose to support.

## The agent interface (MCP)

`xmrtui-mcp` exposes the same core over stdio. Configuration is
environment-only, because an MCP server is spawned by a client and never
sees a command line anyone typed.

| Variable | Meaning |
| --- | --- |
| `XMRTUI_WALLET` | path to a `.xmrw`, or a bare wallet name |
| `XMRTUI_PASSWORD_FILE` | file holding the password — preferred |
| `XMRTUI_PASSWORD` | password inline (visible in `/proc/<pid>/environ`) |
| `XMRTUI_NETWORK` | `mainnet` \| `stagenet` \| `testnet` |
| `XMRTUI_DAEMON` | daemon URL, default `http://127.0.0.1:18081` (may carry `user:pass@`) |
| `XMRTUI_DAEMON_LOGIN` | `user:pass` when the node wants a login |
| `XMRTUI_TOR_SOCKS` | SOCKS5 endpoint for Tor, default `127.0.0.1:9050` |
| `XMRTUI_MAX_SEND` | per-send cap in XMR for `send` (`0` = refuse all; neither cap set = refuse all, see below) |
| `XMRTUI_DAILY_CAP` | rolling 24h fee-inclusive cap in XMR over broadcast sends |
| `XMRTUI_ALLOW_UNCAPPED_SEND` | `1` opts into sends with no caps at all (default: refuse-all when no caps are set) |
| `XMRTUI_ALLOWLIST` | comma/whitespace-separated destination addresses permitted for `send` |
| `XMRTUI_ALLOWLIST_FILE` | file with one permitted destination address per line (`#` comments ignored) |
| `XMRTUI_SEND_COOLDOWN_SECS` | minimum seconds between broadcast sends |
| `XMRTUI_AUDIT_LOG` | path to a JSONL file recording `send` calls and refusals |
| `XMRTUI_MCP_READS` | `1` enables the wallet read tools (`get_balance`, `get_address`, `list_addresses`, `list_transactions`, `new_subaddress`, `get_keys`, `get_tx_key`, `check_tx_key`); default off |
| `CYPHERGOAT_API_KEY` | CypherGoat key (process environment; `.env` loading is disabled per ADR-0004) |
| `GHOSTSWAP_PUBLIC_KEY` | GhostSwap partner public key (ghostswap rail, process environment) |
| `GHOSTSWAP_SECRET` | GhostSwap partner secret; both halves are required |
| `XMRTUI_RELAY` | relay base URL instead of a key (see Swaps); `direct` turns one off |

A missing wallet is not fatal: the server starts and each tool explains
why it cannot work.

| Tool | Input | Output |
| --- | --- | --- |
| `get_balance` | — | address, network, balance/unlocked XMR, scanned and chain height, `synced`, `partial`, new outputs, `sync_error` if any |
| `get_address` | — | the main address and network, from the keys alone (no daemon round-trip) |
| `list_addresses` | — | main plus subaddresses up to the highest handed out or used on chain: label (`main`, `sub 3 rent`), account/minor, address, name, unspent balance; plus `known_subaddresses`, `partial`, heights and `sync_error` if any |
| `new_subaddress` | — | the next account-0 subaddress (`minor` past every handed-out and chain-used index), saved at once; `widened`/`rescanned_from` when the lookahead had to grow and the scan cursor rewound; `save_error`/`sync_error` if any |
| `list_transactions` | `limit` (default 50, cap 500), `kind` (`in`/`out`) | rows newest first (pending first): direction, amount, height, time (null when unknown), tx hash, label, note, fee when this wallet built the send, subaddress label; plus `total`, `returned`, `partial`, heights and `sync_error` if any |
| `get_keys` | — | address, network, view key, spend key (`null` on a watch-only wallet), `view_only`, warning; no sync or network |
| `get_tx_key` | `txid` (64 hex) | a send this wallet built: tx hash, tx key, usage note and its history row when present; no sync; incoming payments return an error |
| `check_tx_key` | `txid`, `tx_key`, `address` (all 64-hex keys plus address) | verify a payment proof against the chain: amount in XMR, height (null while pending), confirmations, `pending`, address, network; needs a connected daemon |
| `validate_address` | `address`, optional `network` | read-only, no sync/network: validates base58 checksum, network, and address type (`standard`/`subaddress`/`integrated`); works even when `XMRTUI_MCP_READS` is off |
| `quote_swap` | `from`, `to` (default `xmr`), `amount` | best rate plus the provider list with each provider's KYC level and risk note |
| `create_swap` | `from`, `to`, `amount`, `payout_address` (default: this wallet), `provider` | deposit address and exact amount to send |
| `swap_status` | optional `order_id`, optional `rail` | with `order_id`, live status from the rail; without `order_id`, saved TUI order metadata (no addresses) |
| `send` | `address`, `amount`, optional `from` (`all`, `main`, `N`, `account/minor`) | tx hash, inputs count and total, change plus fee, `source` label |

`get_balance`, `list_addresses`, `new_subaddress`,
`list_transactions` and `send` sync first, bounded by `SCAN_BATCH ×
SCAN_BATCHES`, so a tool call cannot run for the length of a chain. A
sync failure is reported next to the numbers, not instead of them:
stale balances with a `sync_error` beat no answer, and the list calls
exist so an agent can report on a wallet, not only spend from it.
`new_subaddress` syncs so an index another wallet already used on
chain is never reissued, then saves the cursor at once.

`send` defaults to the aggregate wallet with change to main; its
optional `from` selects one source address (`main`, `N`, or
`account/minor`), restricting inputs and returning change there. A
malformed source is refused before syncing, and the result reports the
`source` label used.

`create_swap` and `send` have no confirmation step. `send` is bounded
by the owner-set spend caps (`XMRTUI_MAX_SEND` per send,
`XMRTUI_DAILY_CAP` per rolling 24 hours), checked in core and
reported under `caps` in `get_balance`/`get_address`; a refusal
names the cap and happens before any sync. Only broadcasts count
toward the daily total — history is the ledger, deduped by
transaction hash, and dropped or refused sends never consume the
allowance. With neither cap set, `send` refuses everything until
the owner opts into uncapped sends with
`XMRTUI_ALLOW_UNCAPPED_SEND=1` — a server nobody configured caps
for must not be an open wallet. The wallet read tools are likewise
off until the owner sets `XMRTUI_MCP_READS=1`: an agent host logs
what it is told, so enumerating balances, addresses and history is
opt-in, not ambient. `quote_swap` needs no opt-in. An agent holding
this server can still spend up to the caps; size that wallet
accordingly, and start on stagenet.

`get_keys` and `get_tx_key` read the wallet directly with no daemon
round-trip; `get_keys` is the most sensitive read tool, exposing the
view and spend keys, and the server instructions say to call it only
when the owner asked for a key export. `check_tx_key` validates its
three arguments (txid and tx key as 32 bytes of hex, then the address)
before the network call, and does not hold the tool-state lock across
that call, so a slow node blocks only the proof check.

## Security model

What is protected, and how:

- **Keys at rest** are inside a ChaCha20-Poly1305 ciphertext whose key is
  Argon2id-derived from the password. The file alone is not enough.
- **Secrets in memory** are `Zeroizing`: spend and view scalars, seeds,
  passwords, derived keys. They are never formatted, printed or logged;
  error strings name the problem, never the value.
- **No secret is stored** that is not needed: the seed is shown once and
  never written; the seed passphrase is used and dropped; the file
  password is typed at every unlock, and a password change proves the old
  one against the file before overwriting it.
- **Addresses are parsed at the UI edge**, so core only ever receives a
  valid destination plus a parsed amount in piconero.
- **Key image exports** are sealed under the wallet's view key with
  ChaCha20-Poly1305, created `0600`, and never overwrite an existing
  path. Anyone holding the view key can decrypt the file, which is the
  point — it is what lets a watch-only wallet read it — so treat it as
  sensitive as the view key itself.
- **Locking is real**: it drops the wallet, not just the screen, and the
  keys are re-derived from the encrypted file on unlock.

What it does not protect against:

- No hardware wallet, no multisig, no air gap. While Argon2id-derived key
  buffers use best-effort `mlock`/`VirtualLock` during encryption and
  decryption, unlocked wallet scalars remain in process memory and can still
  be swapped by the OS when locked memory limits are exhausted or outside the
  KDF window.
- Wallet, contacts, lock and restore-index files are created `0600`.
  The wallet's contents are encrypted regardless; the filename and
  timing are still visible to anyone who can list the directory.
- Metadata leaks where it is inherent: the daemon sees your IP and which
  blocks you fetch, CoinGecko sees that you asked for a rate, CypherGoat
  and the exchange it routes to see the trade. Use Tor or a local node
  if that matters.
- A `seed-passphrase` build links Monero's C crypto through an
  unmaintained 2018 wrapper. The hash is the right one (checked against
  wallet2), but the build is x86_64-only and not something to ship
  broadly without re-checking.
- Contract code is untested: this is not audited software. Test with
  small amounts, on stagenet first.

## Build, features, tests

```bash
# release binary, no checkout
curl -fsSL https://raw.githubusercontent.com/moralpriest/xmrtui/main/install.sh | sh

cargo run --release -p xmrtui-tui        # TUI (release: scanning is CPU work)
cargo build -p xmrtui-mcp                # agent server
cargo test --workspace                   # unit + render + key-routing tests
cargo test -p xmrtui-tui shot -- --nocapture --ignored   # every screen as text
```

The first line fetches the prebuilt release for Linux x86_64, macOS arm64,
or Android arm64 (Termux) via `install.sh`: it checks the published SHA-256,
installs `xmrtui` and `xmrtui-mcp` into `~/.local/bin` (or `$PREFIX/bin` on
Termux, or `XMRTUI_INSTALL_DIR`) and pins a tag with `XMRTUI_VERSION`;
`GITHUB_TOKEN` is only needed for a private fork or to avoid API rate limits.
Windows x86_64 binaries are also published on GitHub Releases. Every other
platform uses the Cargo lines, from a checkout or with `cargo install --git … --locked xmrtui-tui`. The release workflow
(.github/workflows/release.yml) runs on `main` and bumps the version, changelog
and tag itself when release-worthy conventional commits land; manual runs can
force a patch, minor or major bump. It does not run a cold cuprated build on
every push that only touches docs, CI or chores.

| Feature | Package | Effect |
| --- | --- | --- |
| `seed-passphrase` | `xmrtui-core`, `xmrtui-tui` | seed offset support; needs a C compiler and AES-NI |

`seed-passphrase` is off by default. The Cuprate node is always linked and
started at runtime (`/connect local`, the Node pane, or the unlock
auto-start once the machine has chosen it), so the binary is AGPL-3.0.
The default build is otherwise Rust-only.

Tests worth knowing about: a wallet2-compatible mnemonic vector
(spend/view/address checked against monero-seed's suite), a seed-offset
vector produced by `monero-wallet-cli` 0.18.5.4, amount parsing and
formatting round trips, the wallet file round trip including
append-only fields, node-list resolution, `TestBackend` renders of every
screen, and key routing, so a shortcut that eats a keystroke a field
needed fails as a test instead of as a mistyped address.

## Known limits

- Issuing an address past the lookahead (`200`) re-reads from the restore height;
  inside the range it is free.
- A scan that looks short is redone by hand with `/rescan <height>` or
  `/rescan <date>`; nothing notices on its own that a payment should have
  appeared unless it lands on the edge of the scanned range.
- No human confirmation step for MCP `create_swap` and `send` (spend bounds
  are enforced by `XMRTUI_MAX_SEND`, `XMRTUI_DAILY_CAP`, `XMRTUI_ALLOWLIST`,
  and `XMRTUI_SEND_COOLDOWN_SECS`).
- Pre-RingCT outputs cannot be spent.
- For open security and hardening items from the full code review, see
  [`docs/review-report.md`](review-report.md).
