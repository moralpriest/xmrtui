# Monero Daemon Interface

A trait for a connection to a Monero daemon, allowing flexibility over the
choice of transport. From there, all `monero-interface` traits are satisfied.

If you're looking for a literal crate satisfying this, please refer to
[`monero-simple-request-rpc`](https://docs.rs/monero-simple-request-rpc).

This library is usable under no-std, with `alloc`, when the `std` feature (on by
default) is disabled.

### On Allocations and Bounds

This library will not create any allocations due to a response's claimed
length. In order to create an allocation, a response must actually include the
data it claims to have. This prevents a malicious Monero daemon from responding
with a length of `u64::MAX` and immediately causing an out-of-memory kill.

However, a malicious Monero daemon may still respond with a large content
length and then proceed to respond with such a large response. While this
requires the malicious Monero daemon to actually spend their bandwidth,
assigning them a cost to doing this, it can still pose significant risks to
clients.

Accordingly, this library tells the transport a bound on the response size.
These bounds attempt to limit the amount of client bandwidth and memory,
a malicious Monero daemon may waste. Unfortunately, due to Monero's lack of
bounds on block sizes and miner transactions (due to its adaptive scaling),
these bounds may cause the library to be unable to make certain calls if
some presumably ludicrous bounds are exceeded. While this is unlikely to
happen, if you'd like to ensure correctness in every case, even the ludicrous,
you may disable size limits on responses with
`daemon.response_size_limits(false)`.

### Cargo Features

- `std` (on by default): Enables `std` (and with it, more efficient internal
  implementations).

## Vendored copy (0.2.0, MIT)

This is the published 0.2.0 release with two encoding fixes for the binary
epee endpoints, both commented at the patch site in `src/bin_rpc/mod.rs`:

1. **`get_outs.bin` requests encode `amount` as `u64`.** It was tagged and
   written as a single `u8`. Monero's C++ request struct declares
   `uint64_t amount`, and cuprate's strict epee parser rejects the mismatched
   type with a 500.
2. **`get_output_distribution.bin` requests encode `amounts` as a `u64`
   array.** It was tagged as a `u8` array with a one-byte element. Monero
   declares `std::vector<uint64_t> amounts`, and cuprate rejects the old
   encoding with a 500, which made every decoy lookup (and so every send
   quote) fail against the local Cuprate node.

`[patch.crates-io]` in the workspace root points `monero-daemon-rpc` here.
Remove both changes once a release encodes these fields as `u64`; nothing
else in the crate is modified.
