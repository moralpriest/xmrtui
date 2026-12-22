# Changelog

All notable changes to xmrtui are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [0.1.1](https://github.com/moralpriest/xmrtui/compare/v0.1.0...v0.1.1) - 2026-12-07

### Features
- Ship the AGPL-3.0 text with the project and its releases ([ca07988](https://github.com/moralpriest/xmrtui/commit/ca079882bdcbe2bfc46968ca028880f1cecd46bb))
- Add a relay that holds the swap key and sets the referral ([9f75c1b](https://github.com/moralpriest/xmrtui/commit/9f75c1b12af456079c333dee6fc72166932853ac))
- Route swaps through the relay when one is configured ([1a8c33a](https://github.com/moralpriest/xmrtui/commit/1a8c33a5c847ae2dcfdfe52e8b705ce31467e6cf))

### Bug Fixes
- Fetch release assets through the API so private installs work ([05c1ac3](https://github.com/moralpriest/xmrtui/commit/05c1ac3fe3805e5883925650e811b5ebf08b063a))

### Documentation
- The repository is public, so installs need no token ([ed03d93](https://github.com/moralpriest/xmrtui/commit/ed03d936a87dd4c468a06fe0779a0e4e5b575469))
- Record where the relay actually runs ([62eb1d9](https://github.com/moralpriest/xmrtui/commit/62eb1d96f1bf72ff601ed73cfbdf22755d94a619))

### Build & CI
- Pin actions, attest releases and audit dependencies ([5762a6e](https://github.com/moralpriest/xmrtui/commit/5762a6e80750b9ebc5430d81d68c176386aa7bf0))

### Other Changes
- Record the relay's public endpoint in its deploy notes ([3b381a5](https://github.com/moralpriest/xmrtui/commit/3b381a52428776f2743b71de74df2c5dc2d97566))
- Ship v0.1.1 with the project relay compiled in ([bdb3d43](https://github.com/moralpriest/xmrtui/commit/bdb3d4384381cfb726b9baaac10b9721b132d916))

## [0.1.0](https://github.com/moralpriest/xmrtui/commits/v0.1.0) - 2026-12-06

### Features
- Initial xmrtui commit ([8045080](https://github.com/moralpriest/xmrtui/commit/8045080e854d25dbdfdd9ee43786479f10d87ca8))
- **tui**: Tabbed panes, design tokens, real cursor ([34fdc4e](https://github.com/moralpriest/xmrtui/commit/34fdc4ec97d946f2a385ca3758424e0e409c8941))
- **tui**: Slash-driven welcome dashboard ([6105cad](https://github.com/moralpriest/xmrtui/commit/6105cad02f86fbd19db7e0f019fbf00879979a45))
- **tui**: Enlarge the welcome logo ([3e1b3f4](https://github.com/moralpriest/xmrtui/commit/3e1b3f4311f255d938975fc55360a26c624cba7e))
- **tui**: File picker in /open ([cd75377](https://github.com/moralpriest/xmrtui/commit/cd7537785277f8d1616f5372710d183e6f4bcf67))
- **sync**: Scan the near tip first, then backfill ([632e417](https://github.com/moralpriest/xmrtui/commit/632e4175332820d9dae80a732672a3a841f1d3b8))
- **tui**: Card-based dashboard and honest sync status ([fb99f02](https://github.com/moralpriest/xmrtui/commit/fb99f02879764370bb5f54c84d28e63f49d35e3e))
- **wallet**: Scan all accounts, grow the subaddress range, add /rescan ([6b640d6](https://github.com/moralpriest/xmrtui/commit/6b640d61abc0ff136d3c741d590ca22a5614e047))
- **tui**: List what each address holds on the receive screen ([5c0ef1d](https://github.com/moralpriest/xmrtui/commit/5c0ef1ded999b2e041ee42407b99c3abaa1775b3))
- **tui**: Name the address on each side of a transfer ([9d49b22](https://github.com/moralpriest/xmrtui/commit/9d49b22c09520865d610c416517d62338a954f32))
- **tui**: Date every transaction and name the main address ([e01824e](https://github.com/moralpriest/xmrtui/commit/e01824e66fd7471834cfaf2b5fdcaf9a43085e34))
- **tui**: Switch the colour palette with /theme ([a89c566](https://github.com/moralpriest/xmrtui/commit/a89c5661188669458dd588a2845bbc82d02932c5))
- **tui**: Cycle themes with /theme and match Omarchy's set ([a8d50ef](https://github.com/moralpriest/xmrtui/commit/a8d50efb350edee79e26734084875d354855b227))
- **tui**: Make /theme a picker with a live preview ([bc39aa3](https://github.com/moralpriest/xmrtui/commit/bc39aa3d311a65c949e43dc12b0df258d8b851d0))
- **tui**: Hand out subaddresses and make the activity list deal with them ([9c48f2d](https://github.com/moralpriest/xmrtui/commit/9c48f2d9fc84a587ad6b8140aa68ae112d4491d1))
- Sweep, auto-lock, notes with fiat, and seed passphrases ([c91e043](https://github.com/moralpriest/xmrtui/commit/c91e043c7482711136afec604891e2c0ab837d35))
- Fix the trocador key at build time and name subaddresses sub n ([5eede95](https://github.com/moralpriest/xmrtui/commit/5eede95b9841bb8f606fb56699c936511761b855))
- Change the wallet password with /password ([003daa5](https://github.com/moralpriest/xmrtui/commit/003daa5f2488323191fe53b056dede92259ec260))
- Name subaddresses with /name and keep them in section 14 ([f1b43e4](https://github.com/moralpriest/xmrtui/commit/f1b43e4fbbfef0c98321cf466ce52e5a174c8c17))
- Remember the daemon per network in ~/.xmrtui/node ([74e3412](https://github.com/moralpriest/xmrtui/commit/74e3412a212d3d4f262c0493cff18929a98240a1))
- List wallets on the lock screen and hold sends pending until mined ([36ffc9e](https://github.com/moralpriest/xmrtui/commit/36ffc9ee75f949478bec0d77815ff02e9524a5d9))
- Give the lock screen a key per action and center its shelf ([dad7ca1](https://github.com/moralpriest/xmrtui/commit/dad7ca18aa9394d64a212b96e82205d8140fa2f9))
- Announce an incoming payment with a ka-ching and a lit row ([d38a813](https://github.com/moralpriest/xmrtui/commit/d38a813f0617127c47f4708e1fb120e8b6b2422b))
- Preview the receive cue with /sound ([b18dcae](https://github.com/moralpriest/xmrtui/commit/b18dcae7f7d170137b24508579d3fd6d0d66823b))
- Quote any fiat currency with /fiat, not just usd and eur ([e362e4a](https://github.com/moralpriest/xmrtui/commit/e362e4a5b90c25bf9f34bfd06ad869d587115e69))
- Quote fiat per payment, sort by it, and hide money on screen ([2351613](https://github.com/moralpriest/xmrtui/commit/2351613b65310852aa47c8d53556b83fa3e1ba78))
- Open a currency list on bare /fiat and pin favourites ([7d31dab](https://github.com/moralpriest/xmrtui/commit/7d31dab0d439367370957b200e93186d5521b933))
- Filter the fiat list by code or name as you type ([d72e7af](https://github.com/moralpriest/xmrtui/commit/d72e7af432b9f19abf074700dc100e0e70511f4f))
- Swap through CypherGoat and show providers' KYC risk ([622f6bc](https://github.com/moralpriest/xmrtui/commit/622f6bc8a6431fd63f655731cadb5a1204bdf12f))
- Route daemons through Tor, add contacts, fix history accounting ([53fdf36](https://github.com/moralpriest/xmrtui/commit/53fdf36dceb29f54dacdbbc8107ca3fc17a2cf79))
- Ask for an amount with the receive QR ([b0544ff](https://github.com/moralpriest/xmrtui/commit/b0544ff54bbb8bd8a2112bd63542d96aaa6112b2))
- Set a payment request in a card, not a command line ([c1de2aa](https://github.com/moralpriest/xmrtui/commit/c1de2aaee925896e06ef6338165912c3e2154df6))
- Send the affiliate code with every created swap ([f4c55df](https://github.com/moralpriest/xmrtui/commit/f4c55dfe75489b36afe1b3221183528dd2d68573))
- Pick a swap asset by chain, not just ticker ([485d067](https://github.com/moralpriest/xmrtui/commit/485d0678972153e6d6abfa09d02a352287698ed8))
- Put the node in use on the unlock screen ([5ef1b73](https://github.com/moralpriest/xmrtui/commit/5ef1b7314f8e13cbf6857326a53e88a0d06a4e15))
- Show the seed again behind the file password ([7e8f1e4](https://github.com/moralpriest/xmrtui/commit/7e8f1e4494e9460eb54f6666c78cec10bf53d297))
- Hold coins back with coin control, name addresses in place ([0999e4a](https://github.com/moralpriest/xmrtui/commit/0999e4a6a59f8ea9e55224697b8e7d1c5abca02b))
- Tip the project from the wallet, not just from its QR ([427f176](https://github.com/moralpriest/xmrtui/commit/427f176513f2cdaca9754d1be9a45d440da494a8))
- Run a node in-app, start Tor on demand, check payment proofs ([59eb278](https://github.com/moralpriest/xmrtui/commit/59eb27859cf664c1b084c9d5d8734c79353199ba))
- Keep the in-app node syncing while the wallet does anything ([4ff7568](https://github.com/moralpriest/xmrtui/commit/4ff7568a9ad4b4cd55579e595115abbdeecd6298))
- Install the app from a release, not a toolchain ([6b3a5c5](https://github.com/moralpriest/xmrtui/commit/6b3a5c5997c794959dc28b98b8367b0aaaf0f00d))

### Bug Fixes
- Transparent XMR logo background ([5e8fff2](https://github.com/moralpriest/xmrtui/commit/5e8fff2e658953913f9a997c9d484d0ced18f81d))
- Terminal recovery, header align, restore form ([18991c4](https://github.com/moralpriest/xmrtui/commit/18991c4591623e42ba47be4124d2d7f32e183b60))
- **tui**: Node picker connects to the highlighted node ([77fe122](https://github.com/moralpriest/xmrtui/commit/77fe1222a38ed34e3f716fca3d47c8beaf0a975e))
- **tui**: Title names the connection state ([1eaba09](https://github.com/moralpriest/xmrtui/commit/1eaba09bedffcb4b3e87b5bc519997a5ca250edd))
- **tui**: Connected-not-syncing title when no wallet is open ([f7f5118](https://github.com/moralpriest/xmrtui/commit/f7f51181f8215f629fdb193824897b8f562a6af3))
- **wallet**: Restore rejects bad seeds instead of panicking ([f25db70](https://github.com/moralpriest/xmrtui/commit/f25db705526415259ab16f29e9a0d1923741a09c))
- **tui**: Drop the daemon field from /open ([c0cc2af](https://github.com/moralpriest/xmrtui/commit/c0cc2afbdf3053c54ad3d2f9cd7df95803edda03))
- **sync**: Verify scan path live, shrink batches for UI freshness ([0ca87c6](https://github.com/moralpriest/xmrtui/commit/0ca87c6cd799e195ecb0704d24da69e750e33b27))
- **sync**: Keep scan memory from ratcheting up and staying there ([a075836](https://github.com/moralpriest/xmrtui/commit/a07583685be8f083c81adec8a2a6d432be1da11b))
- **sync**: Re-check the node tip before claiming synced ([fccbb04](https://github.com/moralpriest/xmrtui/commit/fccbb04c20e0e9cda0024db52ce471d5e5b94900))
- **wallet**: Scan account 0 subaddresses and count them in the balance ([35f23ed](https://github.com/moralpriest/xmrtui/commit/35f23ed78c2257d4ab8d9008aea93757dcad9de6))
- **core**: Tag a local send with the address it spent from ([55393d9](https://github.com/moralpriest/xmrtui/commit/55393d9bba4d1d634966ac71a9d984e661dcaf1d))
- **tui**: Keep the date when the activity card is narrow ([08d7dc3](https://github.com/moralpriest/xmrtui/commit/08d7dc308f440e57d2e276ad896414ac8b9fb9c5))
- **tui**: Keep the tip moving and stop claiming synced from a stale one ([5ef0770](https://github.com/moralpriest/xmrtui/commit/5ef07706a4d49ea44ac871a54874f3d4ace44fe0))
- **fiat**: Quote USD by default and price the hero balance ([54a6244](https://github.com/moralpriest/xmrtui/commit/54a62443d11d952438b6ecf6a074184bd2691f93))
- Give a bulk chunk a minute and every lane the budget to use it ([691dfde](https://github.com/moralpriest/xmrtui/commit/691dfdea3d3a1497fc377f5cbb071f120957c077))
- Play the right ka-ching for a received payment ([15e2129](https://github.com/moralpriest/xmrtui/commit/15e212966cf1c9b53da2e39dfb51a859f28b450f))
- Make the node re-test discoverable and never leave the connected row blank ([fa4501a](https://github.com/moralpriest/xmrtui/commit/fa4501a18ca7259ee7f09d49b827e5544a14aadb))
- Stop blaming the node for a missing proxy or a cold circuit ([97449e8](https://github.com/moralpriest/xmrtui/commit/97449e86bb855ea93504d2b722b9366c27b8e336))
- Show the request QR instead of a blank scan card ([4e570a4](https://github.com/moralpriest/xmrtui/commit/4e570a462fd08765fbc9cd3e91ed15906a614076))
- Fit the request code into a short window ([f6fa2c9](https://github.com/moralpriest/xmrtui/commit/f6fa2c91b9630b67127e20d921c13be26abb1d1a))

### Refactoring
- Split into core/tui/mcp and add an MCP server ([428590a](https://github.com/moralpriest/xmrtui/commit/428590a2b3b87aa1cfdd765776c10d1d09e4fd8d))

### Documentation
- Add a full wallet reference and fix the stale pane hint ([e54b554](https://github.com/moralpriest/xmrtui/commit/e54b5541acd89b46d2449e355c4ef044b53c0866))
- List what is missing beside the cli wallet and cake ([9617025](https://github.com/moralpriest/xmrtui/commit/9617025a318fe85eb088d8fa62cdde86e335b37b))

### Testing
- Pin the bulk refusal that a node closing the channel produces ([20101bc](https://github.com/moralpriest/xmrtui/commit/20101bc1ce4e7e1c72567640cea29858675e82e5))

### Chores
- **workspace**: Default-members so bare cargo run picks xmrtui ([e28f707](https://github.com/moralpriest/xmrtui/commit/e28f7076ad533e5e3555b9287bc443b8ea666908))
