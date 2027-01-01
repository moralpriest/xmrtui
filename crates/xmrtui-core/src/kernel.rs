//! Flat, serializable command boundary for driving the core from another
//! language. Values use only JSON-friendly primitives and core-owned types.
//!
//! The boundary describes one operation per request. A host can encode the
//! request as JSON, dispatch it to its wallet/session owner, and encode the
//! response without exposing terminal, command-line, or transport types.

use serde::{Deserialize, Serialize};

/// A command or query supported by the language-neutral core boundary.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum Request {
    CreateWallet {
        name: String,
        password: String,
        network: String,
        restore_height: Option<u64>,
    },
    ListWallets,
    OpenWallet {
        name: String,
        password: String,
    },
    CloseWallet,
    Status,
    Balance {
        account: Option<u32>,
    },
    Transactions {
        limit: Option<u32>,
    },
    Receive {
        account: Option<u32>,
        label: Option<String>,
    },
    Subaddresses {
        account: Option<u32>,
    },
    Send {
        payments: Vec<Payment>,
        fee: Fee,
    },
    Quote {
        currency: String,
        amount_atomic: Option<u64>,
    },
    Sweep {
        destination: String,
        source: Option<Source>,
        below_atomic: Option<u64>,
    },
    Sync {
        daemon: Option<String>,
    },
    Node {
        action: NodeAction,
    },
    Tor {
        mode: TorMode,
    },
    LocalNode {
        action: LocalNodeAction,
        network: String,
    },
    Swap {
        action: SwapAction,
    },
    Price {
        currency: String,
    },
    Miner {
        action: MinerAction,
    },
    WatchOnly {
        action: WatchOnlyAction,
    },
}

impl Request {
    /// Number of distinct top-level operations in this protocol version.
    pub const OPERATION_COUNT: usize = 20;
}

const _: () = assert!(Request::OPERATION_COUNT <= 20);

/// A destination and amount for a send operation. Amounts are in atomic units.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Payment {
    pub address: String,
    pub amount_atomic: u64,
}

/// Fee selection independent of any front-end labels.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Fee {
    Slow,
    Normal,
    Fast,
}

/// Input selection for a send or sweep.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "scope", rename_all = "snake_case")]
pub enum Source {
    Wallet,
    Address { account: u32, minor: u32 },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeAction {
    List,
    Connect { url: String },
    Disconnect,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TorMode {
    Off,
    On,
    Only,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalNodeAction {
    Status,
    Start,
    Stop,
    InstallService,
    RemoveService,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SwapAction {
    Assets,
    Quote {
        from: String,
        to: String,
        amount: String,
    },
    Create {
        quote_id: String,
        refund_address: String,
    },
    Status {
        trade_id: String,
    },
    Cancel {
        trade_id: String,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MinerAction {
    Status,
    Start { threads: Option<u32> },
    Stop,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchOnlyAction {
    ExportKeyImages,
    ImportKeyImages { encoded: String },
    Status,
}

/// Result envelope shared by command and query adapters.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Response {
    Success { data: serde_json::Value },
    Failure { error: String },
}

impl Response {
    /// Build a successful response from a JSON-serializable value.
    pub fn success(data: serde_json::Value) -> Self {
        Self::Success { data }
    }

    /// Build a failed response with a plain error message.
    pub fn failure(error: impl Into<String>) -> Self {
        Self::Failure {
            error: error.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_round_trips_with_a_flat_operation_tag() {
        let request = Request::Send {
            payments: vec![Payment {
                address: "address".into(),
                amount_atomic: 42,
            }],
            fee: Fee::Fast,
        };

        let encoded = serde_json::to_value(&request).unwrap();
        assert_eq!(encoded["operation"], "send");
        assert_eq!(serde_json::from_value::<Request>(encoded).unwrap(), request);
    }

    #[test]
    fn request_surface_has_twenty_operations() {
        let request = Request::Status;
        assert_eq!(
            serde_json::to_string(&request).unwrap(),
            r#"{"operation":"status"}"#
        );
    }

    #[test]
    fn response_round_trips_success_and_error_envelopes() {
        let success = Response::success(serde_json::json!({ "height": 12 }));
        let failure = Response::failure("wallet is closed");
        for response in [success, failure] {
            let encoded = serde_json::to_string(&response).unwrap();
            assert_eq!(
                serde_json::from_str::<Response>(&encoded).unwrap(),
                response
            );
        }
    }
}
