# Changelog

All notable changes to xmrtui are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [0.7.2](https://github.com/moralpriest/xmrtui/compare/v0.7.1...v0.7.2) - 2027-01-02

### Bug Fixes
- **swap**: Disable GhostSwap rail ([99ad597](https://github.com/moralpriest/xmrtui/commit/99ad5972b429cc33fa0872c43c387b7d08666653))

### Documentation
- Re-record demo.gif ([d90fcf3](https://github.com/moralpriest/xmrtui/commit/d90fcf321c882cecdfe1dadf34d9f5eec833e6b9))

## [0.7.1](https://github.com/moralpriest/xmrtui/compare/v0.7.0...v0.7.1) - 2027-01-01

### Performance
- **build**: Trim dev/test DWARF debug info to cut CPU, RAM, and disk (#58) ([ed6be95](https://github.com/moralpriest/xmrtui/commit/ed6be95ef7d043f9d17ba946ef159d3661257b9a))
- **ci**: Scope push change detection and use lld on Linux release builds (#59) ([d86e618](https://github.com/moralpriest/xmrtui/commit/d86e618087861b70ee47188ae602b00d6a0f5960))
- **mcp**: Decouple xmrtui-mcp from cuprated, randomx-rs, and iroh (#60) ([7461b10](https://github.com/moralpriest/xmrtui/commit/7461b1033d46bac3da1f2a96c36fcbc987b62109))

### Chores
- **workflow**: Add agent build hygiene and scoped test tasks (#61) ([bad6dd6](https://github.com/moralpriest/xmrtui/commit/bad6dd6429b86cf8966a397bcd62ac81f093049a))

## [0.7.0](https://github.com/moralpriest/xmrtui/compare/v0.6.1...v0.7.0) - 2027-01-01

### Features
- **swap**: Add floating/fixed rate mode, encrypted swap history, and additive dev fee ([84d9776](https://github.com/moralpriest/xmrtui/commit/84d9776645deb91f2a457bfcc12f306462d1473d))

### Refactoring
- **xmrtui-mcp**: Split MCP server responsibilities ([18cf58d](https://github.com/moralpriest/xmrtui/commit/18cf58ddbf6631d2259c75438385f0ba209b5b67))
- **core**: Split large modules and add kernel boundary ([7352799](https://github.com/moralpriest/xmrtui/commit/735279942aa17f47c4dae630754c113972df1eac))
- **tui**: Split oversized UI modules ([1ebcf1e](https://github.com/moralpriest/xmrtui/commit/1ebcf1e34fadb61a0740ee515f3d6fa7ad22fbfb))

### Documentation
- Add design spec for swap rate mode and encrypted swap history ([487b434](https://github.com/moralpriest/xmrtui/commit/487b434c831b9e982f491623c3a809a9a31e271f))
- **mcp**: Add quick setup steps and fix example client config ([13a5732](https://github.com/moralpriest/xmrtui/commit/13a5732c67d2f9b393895d2656b98775a9c15ecf))

### Build & CI
- Bump docker/login-action from 3.7.0 to 4.8.0 (#33) ([5cd4f20](https://github.com/moralpriest/xmrtui/commit/5cd4f20b086afc2d546edd3371c850aa9ab24d66))
- Bump taiki-e/install-action from 2.91.3 to 2.91.6 (#31) ([3118a07](https://github.com/moralpriest/xmrtui/commit/3118a0771b0725e1b05eb690d25277331edf4ae3))
- Run self-hosted Renovate via GitHub Actions ([af89b06](https://github.com/moralpriest/xmrtui/commit/af89b065a1399b5f549e9c24cfcdbcc8a8419845))

### Chores
- **ci**: Remove dependabot config in favor of Renovate ([41b9367](https://github.com/moralpriest/xmrtui/commit/41b9367977102b56351265e7769f8f4fb42c7e0f))
- **renovate**: Restrict automerge to non-major and security updates ([4c64ea8](https://github.com/moralpriest/xmrtui/commit/4c64ea8253be70a0e5d035093e8f2a863096e792))

### Other Changes
- Bump tokio from 1.54.2 to 1.55.0 ([1d97475](https://github.com/moralpriest/xmrtui/commit/1d9747534ca8cf6b02feb49e34c38b8b76367649))
- **relay**: Bump rust from `e8e9a26` to `ee8a323` in /relay (#29) ([8be6455](https://github.com/moralpriest/xmrtui/commit/8be645599aaa5e52c10db9992e6a2bd74f783bc4))
- **relay**: Bump tokio from 1.54.2 to 1.55.0 in /relay (#34) ([eacee69](https://github.com/moralpriest/xmrtui/commit/eacee690dc3fb54c034690646b04aa7215be0f2d))
- **relay**: Bump debian from `e67eeea` to `8fc2319` in /relay (#30) ([1e779c5](https://github.com/moralpriest/xmrtui/commit/1e779c57d551bffc0429d7b740042739c06b01fc))
- Bump sha2 from 0.10.9 to 0.11.3 (#32) ([614479c](https://github.com/moralpriest/xmrtui/commit/614479cf8e0d0be07311772e57354c25df978f25))
- Bump libc from 0.2.191 to 0.2.192 (#36) ([a541000](https://github.com/moralpriest/xmrtui/commit/a5410006bbf1cbd91829ac012df5d49fdeb2e2ca))

## [0.6.1](https://github.com/moralpriest/xmrtui/compare/v0.6.0...v0.6.1) - 2026-12-30

### Performance
- **wallet,tui**: Speed up password change and reduce scan lock contention ([74fabe4](https://github.com/moralpriest/xmrtui/commit/74fabe4f928be59b0b04e4b07964026ce000377a))

### Build & CI
- Parallelize linux fmt, clippy, test, and relay jobs (#49) ([f7e44d3](https://github.com/moralpriest/xmrtui/commit/f7e44d301308d8c655d5fef10bbbd23ef3deec9b))
- Use lld linker on linux and parallel release codegen-units (#51) ([9974441](https://github.com/moralpriest/xmrtui/commit/9974441d68570c46876286499e9d8b8a51329240))
- Add path-based change detection to skip unaffected jobs (#50) ([5e576aa](https://github.com/moralpriest/xmrtui/commit/5e576aa9ceb538631728ef2ca63169869fcdf466))
- Switch Linux CI and release jobs to Blacksmith runners (#52) ([71828bf](https://github.com/moralpriest/xmrtui/commit/71828bf9218500228b2653bd3dab4a45f31192d9))

### Other Changes
- Revert "ci: switch Linux CI and release jobs to Blacksmith runners (#52)" (#53) ([03235be](https://github.com/moralpriest/xmrtui/commit/03235be240230ce1c11af4b6db9a20c10d773204))

## [0.6.0](https://github.com/moralpriest/xmrtui/compare/v0.5.2...v0.6.0) - 2026-12-29

### Features
- **swap**: Add transparent 2% dev fee on XMR-funded swaps ([e894f53](https://github.com/moralpriest/xmrtui/commit/e894f535508ebf369777c1ef65d5059802368067))

### Bug Fixes
- **swap**: Remove duplicate StealthEX rail and fix /swap UX ([dffbd03](https://github.com/moralpriest/xmrtui/commit/dffbd037e11cc580774cc49b888781290a579576))
- **tui**: Show all subaddresses and scroll holdings on receive pane ([cbf69b0](https://github.com/moralpriest/xmrtui/commit/cbf69b033b095a5f520e7048580ad317bbed2359))
- **tui**: Run cargo fmt to fix CI formatting check (#48) ([74c7667](https://github.com/moralpriest/xmrtui/commit/74c766781166b0fa3069e0f61820e576bb73384f))

## [0.5.2](https://github.com/moralpriest/xmrtui/compare/v0.5.1...v0.5.2) - 2026-12-28

### Bug Fixes
- **ci**: Fix cross-platform build, lint, test, and harden workflows ([28b33ef](https://github.com/moralpriest/xmrtui/commit/28b33ef2c602d0b2e394bc828a4cb2539d3b3d5b))

### Build & CI
- Suppress zizmor dangerous-triggers on guarded workflow_run ([27e4b6e](https://github.com/moralpriest/xmrtui/commit/27e4b6e2fd7b5a8708bda4e2b8f78a1455def486))

## [0.5.1](https://github.com/moralpriest/xmrtui/compare/v0.5.0...v0.5.1) - 2026-12-27

### Bug Fixes
- **fiat**: Keep symbol parsing unambiguous, legible, and tested ([d762583](https://github.com/moralpriest/xmrtui/commit/d7625833ecc41d0b22418cbbb121f83da6d828de))

## [0.5.0](https://github.com/moralpriest/xmrtui/compare/v0.4.1...v0.5.0) - 2026-12-25

### Features
- **tui**: Add pane cycling helper and tab/arrow footer hints ([e9ff2b1](https://github.com/moralpriest/xmrtui/commit/e9ff2b15f5aef58f9109040a14022de9793d338e))

## [0.4.1](https://github.com/moralpriest/xmrtui/compare/v0.4.0...v0.4.1) - 2026-12-24

### Performance
- **fiat**: Cache USD history and full FX table for instant currency switching ([37085d5](https://github.com/moralpriest/xmrtui/commit/37085d58bd041cf868d7f177af5f60a412b9303f))

## [0.4.0](https://github.com/moralpriest/xmrtui/compare/v0.3.1...v0.4.0) - 2026-12-24

### Features
- **fiat**: Add PYG support with BRL and ARS coverage ([b07afd9](https://github.com/moralpriest/xmrtui/commit/b07afd94b5abd162c4fc1b6badcf6752e3b0c43a))

## [0.3.1](https://github.com/moralpriest/xmrtui/compare/v0.3.0...v0.3.1) - 2026-12-24

### Bug Fixes
- **swap**: Support non-XMR payout addresses and auto-prompt send ([5f295c5](https://github.com/moralpriest/xmrtui/commit/5f295c5d71efdd9217380d41331622231878f616))

## [0.3.0](https://github.com/moralpriest/xmrtui/compare/v0.2.0...v0.3.0) - 2026-12-24

### Features
- **bootstrap**: Add P2P mainnet node bootstrap over QUIC/UDP (iroh-blobs) ([cbc7d27](https://github.com/moralpriest/xmrtui/commit/cbc7d2765a68a0220f7923113b2d93f0461f34cb))

## [0.2.0](https://github.com/moralpriest/xmrtui/compare/v0.1.2...v0.2.0) - 2026-12-23

### Features
- Auto-update on launch with opt-out ([dc4e381](https://github.com/moralpriest/xmrtui/commit/dc4e381584c542d5be8b99ada24b3a5b4200be64))

### Bug Fixes
- **core**: Address wallet security review findings ([09ff2a2](https://github.com/moralpriest/xmrtui/commit/09ff2a2635fee81d5f0ab4a4b01894d046a1acaf))
- **core**: Harden miner, Tor, Cuprate, watch, auth, swap, and price modules ([1cdbf45](https://github.com/moralpriest/xmrtui/commit/1cdbf45277a0b5a3a446121103867e0855c9c52c))
- **tui**: Address critical, high, medium, and low code review findings ([0722bab](https://github.com/moralpriest/xmrtui/commit/0722bab2b4c0de9d1d612fcd963269fe80557fca))
- **mcp,relay,rpc,install**: Harden spend ledger, validation, body caps, and installer ([cfbec8f](https://github.com/moralpriest/xmrtui/commit/cfbec8f937f291ec1c9e7af9cdc6cb9be6252a01))

### Documentation
- Add review report, architecture, glossary, ADRs, and reconcile drift ([a27f65f](https://github.com/moralpriest/xmrtui/commit/a27f65f7271db020006cbc066344c2807f2eda71))

### Build & CI
- Bump docker/metadata-action from 5.10.0 to 6.2.0 (#3) ([81d6936](https://github.com/moralpriest/xmrtui/commit/81d69369a1dc5220ccf5f65806349059a2425e50))
- Set GH_REPO for release publish without a checkout ([076229d](https://github.com/moralpriest/xmrtui/commit/076229d74e6d7ce11d558119947035602a2bfd35))

### Styling
- **logo**: Switch XMRtui wordmark to Chamfer Mono terminal font ([47bbcb6](https://github.com/moralpriest/xmrtui/commit/47bbcb61a1686e4ac56e5a7804ab65821a916ef5))
- **logo**: Switch XMRtui wordmark to Two-Tone Square-Grid Mono ([6e0ff71](https://github.com/moralpriest/xmrtui/commit/6e0ff71d45d10056feca8a427746f39a27f02d4c))

## [0.1.2](https://github.com/moralpriest/xmrtui/compare/v0.1.1...v0.1.2) - 2026-12-23

### Bug Fixes
- **install,docs**: Fail-closed SHA-256 check, valid cargo install syntax, and 13 MCP tools (#28) ([15c96ce](https://github.com/moralpriest/xmrtui/commit/15c96ce4862ef20a9ef60e1e0b7927c268eae09d))

### Build & CI
- Silence intentional shellcheck SC2016 in release credential helper ([373aacb](https://github.com/moralpriest/xmrtui/commit/373aacbb59fba00672b2693a0a6f204c3a2720c7))
- Bump actions/attest-build-provenance from 2.4.0 to 4.2.2 (#24) ([e15a581](https://github.com/moralpriest/xmrtui/commit/e15a5813dbb327a7e23cecf39688225ec0fa4055))
- Bump docker/setup-buildx-action from 3.12.0 to 4.4.1 (#2) ([7fb552e](https://github.com/moralpriest/xmrtui/commit/7fb552e4f774b3864b06ec20ae46418a666bc6c2))
- Bump sigstore/cosign-installer from 3.10.1 to 4.1.4 (#22) ([e080e9f](https://github.com/moralpriest/xmrtui/commit/e080e9f653601a629bc5212034dc41a978177a47))
- Bump docker/build-push-action from 6.19.2 to 7.4.0 (#21) ([ab973d2](https://github.com/moralpriest/xmrtui/commit/ab973d2306cabd2d393912ff8e72047ec64f94fd))

### Testing
- **tui**: Allow slow CI hosts to finish the seed reveal check ([3148078](https://github.com/moralpriest/xmrtui/commit/31480789aef7c3d5bb40e56c7ecbe655a5c78370))

### Other Changes
- Bump digest_auth from 0.3.1 to 0.4.0 (#26) ([8d779b4](https://github.com/moralpriest/xmrtui/commit/8d779b4eb2520191ca5ee0f32c9c532585a65556))
- Bump rmcp from 3.14.0 to 3.16.0 (#25) ([fc7947a](https://github.com/moralpriest/xmrtui/commit/fc7947af7d87f953ca01dd5b39f2a6384e28b405))
- Bump toml_edit from 0.25.21+spec-1.1.0 to 0.25.22+spec-1.1.0 (#27) ([cb49a33](https://github.com/moralpriest/xmrtui/commit/cb49a33d14275b5e432acbe64cd3b6534f32819b))

## [0.1.1](https://github.com/moralpriest/xmrtui/compare/v0.1.0...v0.1.1) - 2026-12-23

### Bug Fixes
- **ci**: Install actionlint from pinned release and handle --help headlessly ([671511b](https://github.com/moralpriest/xmrtui/commit/671511b53f6912c408bb0442cade7891c201fc81))

## [0.1.0](https://github.com/moralpriest/xmrtui/commits/v0.1.0) - 2026-12-22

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
- Ship the AGPL-3.0 text with the project and its releases ([ca07988](https://github.com/moralpriest/xmrtui/commit/ca079882bdcbe2bfc46968ca028880f1cecd46bb))
- Add a relay that holds the swap key and sets the referral ([9f75c1b](https://github.com/moralpriest/xmrtui/commit/9f75c1b12af456079c333dee6fc72166932853ac))
- Route swaps through the relay when one is configured ([1a8c33a](https://github.com/moralpriest/xmrtui/commit/1a8c33a5c847ae2dcfdfe52e8b705ce31467e6cf))
- Add 8-language i18n support and interactive /lang picker ([b568adc](https://github.com/moralpriest/xmrtui/commit/b568adcc1f0455a7da58f8feceb05dcd8bbcae42))
- **i18n**: Translate every pane label through English keys ([200474f](https://github.com/moralpriest/xmrtui/commit/200474f711d8e25bb8999d215b0cc23568612d95))
- **tui**: Put the local node on the tab row and hide a row that would be cut ([3ef3031](https://github.com/moralpriest/xmrtui/commit/3ef30314c9dec007caf96b8a517234aff4af627c))
- Add OpenAlias recipient resolution and multi-currency fiat support in /send ([4f92249](https://github.com/moralpriest/xmrtui/commit/4f92249e08adc8afa81f3b0efce41d2b0b09318a))
- Add multiple accounts support and interactive /account picker ([2755cef](https://github.com/moralpriest/xmrtui/commit/2755cef6638e2b2d7a2930c2d30c5878a7327f79))
- Persist /lang, watch-only wallets, /keys modal card, seed lang, and debug drawer ([c986928](https://github.com/moralpriest/xmrtui/commit/c986928231052ebac5eedba24893fa3a62b102ef))
- **swap**: Save orders, color KYC risk, translate swap UI ([8123fa9](https://github.com/moralpriest/xmrtui/commit/8123fa9504f9d8c3969948ca1c876d1dfeb14947))
- **tui**: Price each transaction at its block time ([9048dd6](https://github.com/moralpriest/xmrtui/commit/9048dd6dfd42aa8ca14f757ee7cceb13844aaf10))
- Subaddress send source, cached fiat with Kraken fallback, scrollable / palette, and q quit ([2882f0c](https://github.com/moralpriest/xmrtui/commit/2882f0caed6827f869632e497f7dd5b3bc9de45c))
- **tui**: Pick send subaddress with arrows and polish seed reveal ([1d203c4](https://github.com/moralpriest/xmrtui/commit/1d203c4f1daf6313ce56ff30523789273a66ac28))
- **tui**: Wallet backup, send sound cue, Opus chime asset ([3257cfa](https://github.com/moralpriest/xmrtui/commit/3257cfa2a8c8cfdb2793d7e7ca1eb57dd4c129ea))
- Node RPC auth (Digest/Basic) with stored per-node logins ([77d741d](https://github.com/moralpriest/xmrtui/commit/77d741dd1f5cef62e8f577d627ddd9dde3488fdb))
- Automatic node failover ([8ec26a0](https://github.com/moralpriest/xmrtui/commit/8ec26a062a2eebdf9732bae64c8566a106f9384f))
- **tui**: Add node card with optional RPC login ([d44b328](https://github.com/moralpriest/xmrtui/commit/d44b328ae0bf6cf7011207f703a6b0cafe588930))
- Key image export/import and MCP key/proof tools ([3608c28](https://github.com/moralpriest/xmrtui/commit/3608c285e5b4ff3418d7818b6757e0aa29b1aecd))
- Watch-only background sync and desktop payment notifications ([aed15ac](https://github.com/moralpriest/xmrtui/commit/aed15ac7bbab9819201bb44d9873bf00ef4de5c5))
- **watch**: Add one-command /watch enable and /watch disable ([a3cdb14](https://github.com/moralpriest/xmrtui/commit/a3cdb14b8892e56b43fde5aba55f7785e977b7dd))
- **tui**: Add /watch to slash command autocomplete menu ([09d1b79](https://github.com/moralpriest/xmrtui/commit/09d1b7975e1be7abd0d93d14f8f36575997d6a63))
- **watch**: Add macOS launchd and Windows Task Scheduler/Toast support ([7f4de54](https://github.com/moralpriest/xmrtui/commit/7f4de54ec75c82ea06ecaf44ab056946b418da42))
- **local**: Add macOS launchd and Windows Task Scheduler support for /service ([0f95e45](https://github.com/moralpriest/xmrtui/commit/0f95e45e654ec876f5ba9338c6b5031714cda66d))
- **local**: Block MRL spy nodes in Cuprate ([c574c17](https://github.com/moralpriest/xmrtui/commit/c574c17e642a76ac6ad86aa065981ad22dcd44f9))
- **tui**: Add account deletion and contact creation ([9aeb718](https://github.com/moralpriest/xmrtui/commit/9aeb71866e317443e9253abb6d580b915119d9a3))
- **tui**: Accept fiat amounts in request and donation cards ([7907be0](https://github.com/moralpriest/xmrtui/commit/7907be09dc9fd249bdfd20b8f9c701ca287f27c6))
- **logo**: Switch to 3D-1 framed Monero terminal prompt mark ([4909a41](https://github.com/moralpriest/xmrtui/commit/4909a414520da62a972809fba8e35ebe935adaf5))
- **mcp,tui**: Add send allowlist/cooldown/audit, validate_address, and wallet close ([54488a5](https://github.com/moralpriest/xmrtui/commit/54488a5286379bd348eb789221e755c0f4b117a5))
- **android**: Add Android and Termux support ([b5324c6](https://github.com/moralpriest/xmrtui/commit/b5324c6b0b61cad541a7ddc8b4b6de5e4dd1c2a1))
- **security**: XMRWAL02 Argon2id+AAD, memory hardening, MCP fixes, cross-platform home_dir, ADRs ([7e1e8e4](https://github.com/moralpriest/xmrtui/commit/7e1e8e46189706d7d7e1ddbf5e4dd34b29de0619))
- **tui**: Add fee and network pickers ([7e96a9c](https://github.com/moralpriest/xmrtui/commit/7e96a9c1e9a4ada1b4adfb6fcbccbadfb5de464b))
- **tui**: Show version on the wallet launch page ([5fde28c](https://github.com/moralpriest/xmrtui/commit/5fde28c09a913f34c869ac389bc13c4171710601))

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
- Fetch release assets through the API so private installs work ([05c1ac3](https://github.com/moralpriest/xmrtui/commit/05c1ac3fe3805e5883925650e811b5ebf08b063a))
- **clippy**: Apply the lints the newer toolchain rejects ([36f87e2](https://github.com/moralpriest/xmrtui/commit/36f87e260a43282f83e60d99a588b2a764b18b91))
- **audit**: Update the lockfiles and record what upstream blocks ([024020b](https://github.com/moralpriest/xmrtui/commit/024020beaab902df24813d0a6081bdd949a7e70b))
- **tui**: Show ` debug footer hint and clear form state on unlock ([3a41326](https://github.com/moralpriest/xmrtui/commit/3a41326babe6a50290b81b270b444e1086cb5d73))
- **tui**: Show fiat conversion reliably across title, hero, activity, and send review ([cbeb2de](https://github.com/moralpriest/xmrtui/commit/cbeb2de82a366783a2d5169fbce27d99699b1926))
- **tui**: Handle fiat amounts and back off failed price lookups ([0008faf](https://github.com/moralpriest/xmrtui/commit/0008fafc7e4faaabef03d6a3c1860e22dd5d5819))
- **tui**: Avoid blocking /seed and /keys behind active scan batches ([3414963](https://github.com/moralpriest/xmrtui/commit/3414963c2bc7806bc145d4568b97049929af0c3d))
- **logo**: Align x, m, r, t, u, i to uniform x-height ([5808b68](https://github.com/moralpriest/xmrtui/commit/5808b681c40921eac4de08ffcf606c81b84c9055))
- **wallet**: Support reading XMRWAL01 wallets and auto-upgrade to XMRWAL02 on save ([3077536](https://github.com/moralpriest/xmrtui/commit/307753661a91cdd686a15f29935793c2b7531ecd))
- **tui**: Place version on the launch card border ([533948c](https://github.com/moralpriest/xmrtui/commit/533948c0d2bae98691d8ca0489b8413c6ffc395f))

### Performance
- **build**: Use thin LTO for faster release builds ([577cca0](https://github.com/moralpriest/xmrtui/commit/577cca0b433d627f4fe0e1163bdf082e8ddeebfd))

### Refactoring
- Split into core/tui/mcp and add an MCP server ([428590a](https://github.com/moralpriest/xmrtui/commit/428590a2b3b87aa1cfdd765776c10d1d09e4fd8d))
- **tui**: Unify modal overlay dispatch via OverlayKind and handle_overlay_key ([2e49d80](https://github.com/moralpriest/xmrtui/commit/2e49d80afb5e3cfc4ac2cbcc3cda12adfc2bea59))
- **wallet**: Drop legacy XMRWAL01 read support ([8c2aaca](https://github.com/moralpriest/xmrtui/commit/8c2aaca46166071f3b496f6622016e2ca3e59d31))

### Documentation
- Add a full wallet reference and fix the stale pane hint ([e54b554](https://github.com/moralpriest/xmrtui/commit/e54b5541acd89b46d2449e355c4ef044b53c0866))
- List what is missing beside the cli wallet and cake ([9617025](https://github.com/moralpriest/xmrtui/commit/9617025a318fe85eb088d8fa62cdde86e335b37b))
- The repository is public, so installs need no token ([ed03d93](https://github.com/moralpriest/xmrtui/commit/ed03d936a87dd4c468a06fe0779a0e4e5b575469))
- Record where the relay actually runs ([62eb1d9](https://github.com/moralpriest/xmrtui/commit/62eb1d96f1bf72ff601ed73cfbdf22755d94a619))
- Add SECURITY.md, fee disclosures, and VHS demo tape ([2db3c70](https://github.com/moralpriest/xmrtui/commit/2db3c704fb15360787e788dff69f10a6cf14a2bf))
- Record and embed assets/demo.gif in README ([660bb67](https://github.com/moralpriest/xmrtui/commit/660bb6797dfacb25b2eeda720cfda3cc5f947807))
- Describe the eight tabs, the hidden tab row and /lang ([c648f8e](https://github.com/moralpriest/xmrtui/commit/c648f8e9a1a67c0389f794c413b7e7474770cf5d))
- Document macOS launchd and Windows Task Scheduler support for /service ([c039bab](https://github.com/moralpriest/xmrtui/commit/c039babf153f70172f0b4c03404d08054519b177))
- **readme**: Document /network command and picker ([c32e2ec](https://github.com/moralpriest/xmrtui/commit/c32e2ecadc59fae31f8e945abede6d024e01b17b))

### Build & CI
- Pin actions, attest releases and audit dependencies ([5762a6e](https://github.com/moralpriest/xmrtui/commit/5762a6e80750b9ebc5430d81d68c176386aa7bf0))
- Point action pins at commits that exist ([0821b66](https://github.com/moralpriest/xmrtui/commit/0821b66694b5569ad675564df5eedea396ff8488))
- Harden workflows with clippy, nextest, cross-check, cargo-deny, and matrix release ([174a981](https://github.com/moralpriest/xmrtui/commit/174a981d1cc9872f4481c202aa8ef4f1d2fdc21a))
- Fix actionlint install, cargo-deny scope, and swap test rustls provider ([4825558](https://github.com/moralpriest/xmrtui/commit/48255586ac4207571dded1406f21c6aa9a4bc645))
- Quote actionlint path in YAML block scalar for shellcheck ([28bb685](https://github.com/moralpriest/xmrtui/commit/28bb68558fdc37f171621a90ae7660af743efbe5))
- Fix zizmor workflow lint findings and cargo fmt ([3da188b](https://github.com/moralpriest/xmrtui/commit/3da188bec86654c2623eb53f6b7f8b688afea806))
- Set dependabot cooldown to 7 days for zizmor ([e52093f](https://github.com/moralpriest/xmrtui/commit/e52093f32522a3675ab8354433e4a0ad1d92fda9))
- Automate releases with changelog and version bumps ([e28154b](https://github.com/moralpriest/xmrtui/commit/e28154b9a4671dc8caadae8fad1f747d7b0b3e96))
- Optimize workflows to reduce GitHub Actions minutes ([b668702](https://github.com/moralpriest/xmrtui/commit/b6687027c4717bb49a43cb5918b2f8153c8db137))

### Testing
- Pin the bulk refusal that a node closing the channel produces ([20101bc](https://github.com/moralpriest/xmrtui/commit/20101bc1ce4e7e1c72567640cea29858675e82e5))
- **swap**: Allow deprecated ring default_provider in isolated tests ([7cdce50](https://github.com/moralpriest/xmrtui/commit/7cdce50bf12b47c3f84f76e212fe1d113e01dbf9))

### Chores
- **workspace**: Default-members so bare cargo run picks xmrtui ([e28f707](https://github.com/moralpriest/xmrtui/commit/e28f7076ad533e5e3555b9287bc443b8ea666908))
- Add Taskfile, CI, macOS/Windows release targets, and ratatui/release optimizations ([1f1dc2d](https://github.com/moralpriest/xmrtui/commit/1f1dc2d447dd3705299a5ade9e91e63343b86b69))
- **deps**: Update all dependencies and adapt to the new APIs ([8067aee](https://github.com/moralpriest/xmrtui/commit/8067aee04267a49350bd9e9b89addca405e1c5d7))
- Add Monero wallet CLI log ([aaf358e](https://github.com/moralpriest/xmrtui/commit/aaf358e746767adfc02a21280059ceb8cbece18b))
- Share OS unit helpers, vendor monero-daemon-rpc, and update core/tui/mcp ([1ec710e](https://github.com/moralpriest/xmrtui/commit/1ec710e2cf1c79522dc86cf3bdc47e32b4ba966c))
- Add Renovate config for security alerts and dependency automerge ([8f193bb](https://github.com/moralpriest/xmrtui/commit/8f193bbddec36551679db6a6d62291ac674d92d5))
- Improve README demo tape and GIF using testnet wallet ([6267c4b](https://github.com/moralpriest/xmrtui/commit/6267c4bfaa8523bff0267689559c2aec7659ff3e))
- Show all 8 tabs in order, longer wallet view, and slash menu in demo ([77438a4](https://github.com/moralpriest/xmrtui/commit/77438a48996e56a4144166dbbbd1461a10267e5f))
- Fix demo recording lock and cleanly exit xmrtui ([69f1b2c](https://github.com/moralpriest/xmrtui/commit/69f1b2caf6f50319b24064303c579bb2daef8969))
- Fix CI clippy and formatting failures ([ead5243](https://github.com/moralpriest/xmrtui/commit/ead52431bcfcc16839815933e11b2cc504d0792d))
- Reset version to 0.0.0 for initial v0.1.0 release ([a70287c](https://github.com/moralpriest/xmrtui/commit/a70287cd52d37b76340f61fbe9142e76c4922e48))

### Styling
- Run cargo fmt over the workspace so the Format job passes ([65128a7](https://github.com/moralpriest/xmrtui/commit/65128a78dc3dd3ff110c9d73d813da4a1ade16d2))
- **logo**: Capitalize XMR in XMRtui wordmark ([99d1c9d](https://github.com/moralpriest/xmrtui/commit/99d1c9d8a55c6f33c2569278a5c64b11c2cbef16))

### Other Changes
- Record the relay's public endpoint in its deploy notes ([3b381a5](https://github.com/moralpriest/xmrtui/commit/3b381a52428776f2743b71de74df2c5dc2d97566))
- Ship v0.1.1 with the project relay compiled in ([bdb3d43](https://github.com/moralpriest/xmrtui/commit/bdb3d4384381cfb726b9baaac10b9721b132d916))
- Let the audit action publish its check run ([9f8216a](https://github.com/moralpriest/xmrtui/commit/9f8216aa8ae30f94b197ed9993169b9d60f1458e))
- Check every push, not just release tags ([d18c631](https://github.com/moralpriest/xmrtui/commit/d18c6316b15c540a5dc2104d8cdb63b0adf92ed7))
- Let the ci workflow be run by hand ([a8110a1](https://github.com/moralpriest/xmrtui/commit/a8110a114e02387b493356037858866020a021bc))
- Test that ci runs on a push to main ([cb1773f](https://github.com/moralpriest/xmrtui/commit/cb1773f7b5d852e06d364f5f71e92d0e97334e99))
- Prefer the local node and show which node is connected ([5b54379](https://github.com/moralpriest/xmrtui/commit/5b543798158aae288e5440b58c06f8865700ddab))
- Say peers unknown when the node does not count them ([9768b36](https://github.com/moralpriest/xmrtui/commit/9768b36e78ca1411e6439b5c876c5c4cb46e68ca))
- Perf pass, MCP read tools + spend caps, fiat entry, payment notification ([b4e8a5a](https://github.com/moralpriest/xmrtui/commit/b4e8a5ae03b81f5426474430e55d7ce23c64aabb))
- /miner solo mining, scan fix, fiat amounts in /swap ([291141e](https://github.com/moralpriest/xmrtui/commit/291141eefd1afa3ba0b39083344b5557064f565d))
- Refresh the feature matrix: fiat, notification, /miner ([770c2f0](https://github.com/moralpriest/xmrtui/commit/770c2f0e2a6fa71ff1215415f73267014a21dac8))
- Fail closed: MCP caps and reads, Tor-checked HTTP clients, 0600 files ([4857551](https://github.com/moralpriest/xmrtui/commit/4857551c1c36318123acd1cefa452f8f962522db))
- Security, architecture, swap fiat, and ratatui UX polish ([8bace53](https://github.com/moralpriest/xmrtui/commit/8bace53083dca7eed11e0ee02016bf3e07894b8a))
- Add Stratum pool mining, popular pool presets, and 1% mainnet dev fee ([66faa0d](https://github.com/moralpriest/xmrtui/commit/66faa0df07c3a22ffc13479b1a4f8d4d34c6e844))
- Add xmrtui Prompt M logo kit and wire into README ([405a412](https://github.com/moralpriest/xmrtui/commit/405a41206aa8fe3dac45314caeba72a7157ef066))
